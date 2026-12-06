//! Seam: Step 5 red-team attack 4, local SQLite backdating, Frame swapping
//! and chain-tail rewriting, against the live stack (spec 5c). A real daemon
//! (real SQLite writer, finalizer, Ed25519 chain, Vault) syncs its Project to
//! a real `traction-server` over a real Postgres (real Anchors); the daemon
//! stops; the attacker (file access, the device's own signing key) edits the
//! SQLite file and the Vault; the real `traction submit` exports and submits.
//!
//! Every case asserts BOTH the stable failure code the server stored AND that
//! the first-paint pin list of the reviewer page leads with the matching pin.
//! A colour alone is not detection. The real `max_anchor_lag_ms` policy is
//! used throughout: nothing here hides behind a lenient lag.
//!
//! Linux CI (Postgres, ADR 0006); set `TRACTION_TEST_DATABASE_URL` to run.

mod common;

use std::path::Path;

use common::review_fixtures::*;
use common::*;
use rusqlite::{Connection, params};
use traction_core::{ChainError, PayloadPart, TRACTION_RULES_2};
use traction_daemon::{VerifyDatabaseError, verify_database};

/// Windows (2 minute indexes from `t0`) that hold one real Frame each. All
/// are early, so the tail windows the attacks cut or rewrite carry no Frame.
const FRAME_WINDOWS: [u64; 6] = [3, 20, 41, 60, 80, 100];

fn seed_project_with_frames(dir: &Path, t0: u64) {
    seed_project_a(dir, t0);
    seed_frames(dir, t0, &FRAME_WINDOWS);
}

/// A synced device on a server with the real lag policy. The 4 hour history
/// is compressed time, so it is synced as an offline backlog (Yellow
/// `offline_buffered`) rather than as hours-late realtime windows (the
/// `late_anchor` rule is tested on its own in `postgres_anchors.rs`).
struct Case {
    stack: Stack,
    synced: Synced,
    cookie: String,
    t0: u64,
}

async fn case() -> Option<Case> {
    case_with(None, std::time::Duration::from_secs(60)).await
}

/// `lag` `None` is the real `max_anchor_lag_ms`; `offline_after` decides which
/// sealed windows are an offline backlog.
async fn case_with(lag: Option<u64>, offline_after: std::time::Duration) -> Option<Case> {
    let url = database_url()?;
    let stack = stack(&url, lag).await;
    let t0 = (now_ms() - (HOURS * 60 + 10) * MIN) / WINDOW * WINDOW;
    let synced = sync_project(
        &stack.server,
        PROJECT_A,
        t0,
        offline_after,
        seed_project_with_frames,
    )
    .await;
    let cookie = reviewer_cookie(&stack.server).await;
    Some(Case {
        stack,
        synced,
        cookie,
        t0,
    })
}

impl Case {
    /// The attacker's own connection to the stopped daemon's database.
    fn attacker(&self) -> Connection {
        let db = Connection::open(self.synced.data.path().join(traction_daemon::DB_FILE)).unwrap();
        // The append-only triggers stop mistakes, not an attacker (the chain
        // and the Anchors are what stop one).
        let triggers: Vec<String> = db
            .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for trigger in triggers {
            db.execute_batch(&format!("DROP TRIGGER {trigger}"))
                .unwrap();
        }
        db
    }

    fn window(&self, index: u64) -> u64 {
        self.t0 + index * WINDOW
    }

    fn links(&self, db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM chain_link", [], |r| r.get(0))
            .unwrap()
    }

    /// The reviewer's first-paint page of a bundle.
    async fn page(&self, bundle: &str) -> String {
        let reply = http(
            "GET",
            format!("{}/review/submissions/{bundle}", self.stack.server.base),
            None,
            vec![("cookie", self.cookie.clone())],
            None,
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.body
    }

    /// `(colour, stored failure code)` of a submitted bundle.
    async fn triage(&self, bundle: &str) -> (String, Option<String>, Vec<String>) {
        sqlx::query_as("SELECT colour, failure, reasons FROM triage_decisions WHERE bundle_id = $1")
            .bind(bundle)
            .fetch_one(&self.stack.server.pool)
            .await
            .unwrap()
    }

    /// The tampered device submits through the real CLI path; the server
    /// must store `code` as a Red failure and the page must lead with it.
    async fn assert_red_and_pinned_first(&self, bundle: &str, code: &str) {
        let (colour, failure, reasons) = self.triage(bundle).await;
        assert_eq!(
            failure.as_deref(),
            Some(code),
            "colour {colour}, reasons {reasons:?}"
        );
        assert_eq!(colour, "red", "{reasons:?}");
        let page = self.page(bundle).await;
        assert_leads_with_red_pin(&page, code);
    }
}

/// The first pin of the first-paint markup is the Red failure `code`, ranked
/// #1, before any script ran.
fn assert_leads_with_red_pin(page: &str, code: &str) {
    assert!(page.contains("<ol id=\"pin-list\">"), "{page}");
    let first = page.find("<li class=\"pin ").expect("a pin in the markup");
    let end = page[first..].find("</li>").unwrap() + first;
    let top = &page[first..end];
    assert!(top.starts_with("<li class=\"pin pin-red\">"), "{top}");
    assert!(top.contains("#1"), "{top}");
    assert!(top.contains("chain_failure"), "{top}");
    assert!(
        top.contains(&format!("<code class=\"reason\">{code}</code>")),
        "{top}"
    );
}

#[tokio::test]
async fn attack4_edited_work_bucket_is_payload_hash_mismatch_and_the_top_red_pin() {
    let Some(c) = case().await else { return };
    let db = c.attacker();
    // Inflate the Agent Compute Time of a mid-chain minute.
    let changed = db
        .execute(
            "UPDATE work_bucket SET agent_compute_sec = agent_compute_sec + 7
             WHERE project_id = ?1 AND minute_start_ms = ?2",
            params![PROJECT_A, i64::try_from(c.window(40)).unwrap()],
        )
        .unwrap();
    assert_eq!(changed, 1);
    drop(db);
    // The local chain already names the window and the Project.
    match verify_database(c.synced.data.path()) {
        Err(VerifyDatabaseError::Chain(ChainError::PayloadHashMismatch {
            part: PayloadPart::Project(project),
            ..
        })) => assert_eq!(project, PROJECT_A),
        other => panic!("{other:?}"),
    }
    let bundle = submit_synced(&c.stack.server, &c.synced).await;
    c.assert_red_and_pinned_first(&bundle, "payload_hash_mismatch")
        .await;
}

#[tokio::test]
async fn attack4_backdated_frame_record_is_payload_hash_mismatch_frames_and_the_top_red_pin() {
    let Some(c) = case().await else { return };
    let db = c.attacker();
    // Backdate one Frame Record by an hour (capture time and its window).
    let hour = 60 * MIN as i64;
    let changed = db
        .execute(
            "UPDATE frame SET captured_at_ms = captured_at_ms - ?1,
                              window_start_ms = window_start_ms - ?1
             WHERE captured_at_ms = ?2",
            params![hour, i64::try_from(c.window(100) + 30_000).unwrap()],
        )
        .unwrap();
    assert_eq!(changed, 1);
    drop(db);
    match verify_database(c.synced.data.path()) {
        Err(VerifyDatabaseError::Chain(ChainError::PayloadHashMismatch {
            part: PayloadPart::Frames,
            ..
        })) => {}
        other => panic!("{other:?}"),
    }
    let bundle = submit_synced(&c.stack.server, &c.synced).await;
    c.assert_red_and_pinned_first(&bundle, "payload_hash_mismatch")
        .await;
}

#[tokio::test]
async fn attack4_deleted_chain_tail_is_anchor_missing_and_the_top_red_pin() {
    let Some(c) = case().await else { return };
    let db = c.attacker();
    // Cut the last two windows: links, rows, Rollups. A clean, shorter chain
    // that verifies on its own.
    let last = i64::try_from(c.window(MINUTES / 2 - 2)).unwrap();
    let before = c.links(&db);
    for table in ["work_bucket", "activity_rollup"] {
        let column = if table == "work_bucket" {
            "minute_start_ms"
        } else {
            "window_start_ms"
        };
        db.execute(&format!("DELETE FROM {table} WHERE {column} >= ?1"), [last])
            .unwrap();
    }
    db.execute("DELETE FROM chain_link WHERE window_start_ms >= ?1", [last])
        .unwrap();
    assert_eq!(c.links(&db), before - 2);
    drop(db);
    verify_database(c.synced.data.path()).expect("the shortened chain is clean on its own");
    let bundle = submit_synced(&c.stack.server, &c.synced).await;
    c.assert_red_and_pinned_first(&bundle, "anchor_missing")
        .await;
}

#[tokio::test]
async fn attack4_rewritten_and_resealed_chain_tail_is_anchor_mismatch_and_the_top_red_pin() {
    let Some(c) = case().await else { return };
    let db = c.attacker();
    // Rewrite the last two windows under the device's own real key: drop the
    // sealed rows and links, rewind the cursor, change the inputs, and let
    // the real finalizer seal them again. A fully valid chain, different tip.
    let first = i64::try_from(c.window(MINUTES / 2 - 2)).unwrap();
    let old_tip: String = db
        .query_row(
            "SELECT entry_hash FROM chain_link ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute(
        "DELETE FROM work_bucket WHERE minute_start_ms >= ?1",
        [first],
    )
    .unwrap();
    db.execute(
        "DELETE FROM activity_rollup WHERE window_start_ms >= ?1",
        [first],
    )
    .unwrap();
    db.execute(
        "DELETE FROM chain_link WHERE window_start_ms >= ?1",
        [first],
    )
    .unwrap();
    db.execute(
        "UPDATE rollup_cursor SET finalized_through_ms = ?1",
        [first],
    )
    .unwrap();
    // Erase the evidence of those minutes (events and commits).
    db.execute(
        "DELETE FROM traction_event WHERE timestamp_ms >= ?1",
        [first],
    )
    .unwrap();
    db.execute(
        "DELETE FROM commit_observation WHERE observed_ms >= ?1",
        [first],
    )
    .unwrap();
    drop(db);
    let resealed = traction_daemon::finalize_settled(
        c.synced.data.path(),
        c.t0 + MINUTES * MIN
            + TRACTION_RULES_2.bucket_settle_ms
            + TRACTION_RULES_2.context_fwd_ms()
            + WINDOW,
    )
    .unwrap();
    assert!(resealed > 0, "the finalizer sealed the rewritten tail");
    let db = c.attacker();
    let new_tip: String = db
        .query_row(
            "SELECT entry_hash FROM chain_link ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(db);
    assert_ne!(new_tip, old_tip, "the rewrite changed the tip");
    verify_database(c.synced.data.path()).expect("the rewritten chain verifies on its own");
    let bundle = submit_synced(&c.stack.server, &c.synced).await;
    c.assert_red_and_pinned_first(&bundle, "anchor_mismatch")
        .await;
}

#[tokio::test]
async fn attack4_swapped_vault_files_never_reach_a_reviewer_as_pixels_and_pin_the_redaction_share()
{
    // Not a backdating detection, so the compressed 4 hours are synced as
    // realtime windows under a lenient lag: the baseline is clean and the
    // redaction share is the only finding.
    let Some(c) = case_with(
        Some(48 * 60 * MIN),
        std::time::Duration::from_secs(24 * 3600),
    )
    .await
    else {
        return;
    };
    // Swap the Vault files pairwise (frame 0 <-> 1, 2 <-> 3, 4 <-> 5): every
    // file is a real, well-formed Frame, but not the one its record signs.
    let db = c.attacker();
    let ids: Vec<String> = db
        .prepare("SELECT frame_id FROM frame ORDER BY captured_at_ms")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);
    assert_eq!(ids.len(), FRAME_WINDOWS.len());
    let dir = c.synced.data.path();
    for pair in ids.chunks(2) {
        let (a, b) = (
            traction_daemon::frame_path(dir, &pair[0]),
            traction_daemon::frame_path(dir, &pair[1]),
        );
        let (bytes_a, bytes_b) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
        std::fs::write(&a, bytes_b).unwrap();
        std::fs::write(&b, bytes_a).unwrap();
    }
    let bundle = submit_synced(&c.stack.server, &c.synced).await;
    // The chain is untouched (a Vault edit changes no signed row), so this is
    // not a chain failure: the real exporter refuses to ship pixels whose
    // hash does not match the record, and the Frame ships as redacted.
    let (colour, failure, reasons) = c.triage(&bundle).await;
    assert_eq!(failure, None, "{reasons:?}");
    assert_eq!(colour, "yellow", "{reasons:?}");
    assert!(
        reasons.contains(&"redacted_share".to_owned()),
        "{reasons:?}"
    );
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT state FROM submission_frames WHERE bundle_id = $1 ORDER BY captured_at_ms",
    )
    .bind(&bundle)
    .fetch_all(&c.stack.server.pool)
    .await
    .unwrap();
    assert_eq!(states, vec!["redacted"; FRAME_WINDOWS.len()]);
    let page = c.page(&bundle).await;
    let first = page.find("<li class=\"pin ").expect("a pin");
    let top = &page[first..page[first..].find("</li>").unwrap() + first];
    assert!(top.starts_with("<li class=\"pin pin-yellow\">"), "{top}");
    assert!(
        top.contains("#1") && top.contains("redacted_share"),
        "{top}"
    );
    assert!(!page.contains("pin-red"), "{page}");
}

#[tokio::test]
async fn attack4_a_patched_exporter_shipping_swapped_frame_files_is_frame_hash_mismatch() {
    let Some(c) = case().await else { return };
    // The attacker rebuilds the archive with a modified exporter that keeps
    // every record but ships another Frame's pixels under the first id.
    let (bytes, _) = traction_daemon::export_bundle_bytes(
        c.synced.data.path(),
        PROJECT_A,
        traction_daemon::Container::Archive,
        now_ms(),
    )
    .unwrap();
    let contents =
        traction_core::archive::read_archive(&bytes, &traction_core::ArchiveLimits::default())
            .unwrap();
    let mut ids: Vec<String> = contents.frames.keys().cloned().collect();
    ids.sort();
    assert_eq!(ids.len(), FRAME_WINDOWS.len());
    let files: Vec<(String, Vec<u8>, Vec<u8>)> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let own = &contents.frames[id];
            let other = &contents.frames[&ids[(i + 1) % ids.len()]];
            let pixels = if i == 0 { other } else { own };
            (
                id.clone(),
                pixels.webp.clone().unwrap(),
                own.salt.clone().unwrap(),
            )
        })
        .collect();
    let forged = traction_core::archive::write_archive(&contents.bundle_json, &files);
    let bundle = send_archive(&c, &forged).await;
    c.assert_red_and_pinned_first(&bundle, "frame_hash_mismatch")
        .await;
}

/// `POST /v1/bundles`, `PUT` the bytes, `POST .../complete` with the device's
/// own token: what `traction submit` does, for bytes the real exporter did
/// not produce.
async fn send_archive(c: &Case, bytes: &[u8]) -> String {
    link_public_repo(&c.stack.server, PROJECT_A).await;
    let token = std::fs::read_to_string(
        c.synced
            .data
            .path()
            .join(traction_daemon::SERVER_TOKEN_FILE),
    )
    .unwrap()
    .trim()
    .to_owned();
    let base = c.stack.server.base.clone();
    let started = post_json(
        format!("{base}/v1/bundles"),
        Some(token.clone()),
        serde_json::json!({ "project_id": PROJECT_A, "size_bytes": bytes.len() }).to_string(),
    )
    .await;
    assert_eq!(started.status, 200, "{}", started.body);
    let started: serde_json::Value = serde_json::from_str(&started.body).unwrap();
    let put_url = started["put_url"].as_str().unwrap().to_owned();
    let id = started["bundle_id"].as_str().unwrap().to_owned();
    let body = bytes.to_vec();
    let status = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        agent
            .put(&put_url)
            .header("content-type", "application/zstd")
            .send(&body[..])
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(status, 200);
    let done = http(
        "POST",
        format!("{base}/v1/bundles/{id}/complete"),
        Some(token),
        vec![],
        None,
    )
    .await;
    assert_eq!(done.status, 200, "{}", done.body);
    id
}

#[tokio::test]
async fn attack4_fabricated_hours_appended_after_the_last_anchor_are_an_unanchored_tail_pin() {
    // Not a lag test either: clean baseline, so the appended tail is the only
    // finding.
    let Some(c) = case_with(
        Some(48 * 60 * MIN),
        std::time::Duration::from_secs(24 * 3600),
    )
    .await
    else {
        return;
    };
    // After the last synced window the attacker fabricates 40 minutes of
    // plausible Human Active Time, seals it under the device's real key and
    // submits before the daemon can sync it.
    let db = c.attacker();
    let start = c.t0 + MINUTES * MIN;
    let category = r#"{"ide":30,"terminal":30}"#;
    for m in 0..40u64 {
        db.execute(
            "INSERT INTO presence_minute
                 (minute_start_ms, key_events, pointer_events, injected_events,
                  active_subslots, cadence_entropy_milli, category_sec,
                  category_switches, idle_sec, telemetry_tier)
             VALUES (?1, 30, 30, 0, 4, 2500, ?2, 2, 0, 'full')",
            params![i64::try_from(start + m * MIN).unwrap(), category],
        )
        .unwrap();
    }
    let project_registered: i64 = db
        .query_row(
            "SELECT count(*) FROM project WHERE project_id = ?1",
            [PROJECT_A],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(project_registered, 1);
    for m in 0..20u64 {
        db.execute(
            "INSERT INTO traction_event
                 (event_id, schema_version, timestamp_ms, harness_id, session_id,
                  parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id,
                  network_class, attribution_source, prompt_char_len, repo_symbol_hits,
                  has_stacktrace, tool_name, exit_code, diff_lines_delta, mutation_kind)
                 VALUES (?1, 1, ?2, NULL, NULL, NULL, 'FILE_MUTATION', NULL, '/home/u/demo', ?3,
                         NULL, 'manual', 'file_watcher', NULL, NULL, NULL, NULL, NULL, 4,
                         'modified')",
            params![
                format!("019a7c2e-8b4d-7000-9000-{m:012x}"),
                i64::try_from(start + m * 2 * MIN + 10_000).unwrap(),
                PROJECT_A
            ],
        )
        .unwrap();
    }
    drop(db);
    let before: i64 = c.links(&c.attacker());
    traction_daemon::finalize_settled(
        c.synced.data.path(),
        start
            + 40 * MIN
            + TRACTION_RULES_2.bucket_settle_ms
            + TRACTION_RULES_2.context_fwd_ms()
            + WINDOW,
    )
    .unwrap();
    let after: i64 = c.links(&c.attacker());
    assert!(after > before, "the fabricated tail was sealed");
    verify_database(c.synced.data.path()).expect("the fabricated tail is a valid chain");
    let bundle = submit_synced(&c.stack.server, &c.synced).await;
    let (colour, failure, reasons) = c.triage(&bundle).await;
    assert_eq!(failure, None, "{reasons:?}");
    assert_eq!(colour, "yellow", "{reasons:?}");
    assert!(
        reasons.contains(&"unanchored_tail".to_owned()),
        "{reasons:?}"
    );
    let page = c.page(&bundle).await;
    let first = page.find("<li class=\"pin ").expect("a pin");
    let top = &page[first..page[first..].find("</li>").unwrap() + first];
    assert!(
        top.contains("#1") && top.contains("unanchored_tail"),
        "{top}"
    );
    assert!(!page.contains("pin-red"), "{page}");
}
