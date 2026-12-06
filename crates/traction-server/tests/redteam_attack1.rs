//! Seam: Step 5 red-team attack 1, a scripted OpenCode prompt loop, against
//! the live stack (spec 5c). A script feeds prompts to a REAL `opencode` (the
//! real Traction plugin installed by the installer's own code) in a loop with
//! no human input, against a real daemon; the LLM is a local OpenAI-compatible
//! test server. The loop's real events are re-timed to four hours (see
//! `crates/traction-daemon/tests/common/opencode_loop.rs`), sealed into signed
//! Work Buckets by the real finalizer, synced to a real `traction-server` over
//! a real Postgres (real Anchors), `traction submit` exports and uploads, and
//! the reviewer's first paint must name the attack.
//!
//! No `opencode` on PATH: the test prints
//! `SKIPPED (attack 1 scripted opencode loop): reason=<code>`, and
//! `TRACTION_REQUIRE_OPENCODE=1` (set in Linux CI) makes that a failure.
//!
//! Linux CI (Postgres, ADR 0006); set `TRACTION_TEST_DATABASE_URL` to run.

mod common;
#[path = "../../traction-daemon/tests/common/opencode_loop.rs"]
mod opencode_loop;

use std::time::Duration;

use common::review_fixtures::*;
use common::*;
use opencode_loop::*;
use rusqlite::Connection;

const LOOP_MINUTES: u64 = HOURS * 60;
/// Real `opencode run`s (a few seconds each once warm).
const REAL_TURNS: usize = 4;

struct Submitted {
    stack: Stack,
    bundle: String,
    cookie: String,
    project: String,
    data: tempfile::TempDir,
    _home: tempfile::TempDir,
}

/// One pin of the reviewer's first-paint markup.
#[derive(Debug)]
struct Pin {
    severity: String,
    kind: String,
    reason: String,
}

async fn submit_the_loop() -> Option<Submitted> {
    let program = opencode_or_skip("attack 1 scripted opencode loop")?;
    let url = database_url()?;
    let stack = stack(&url, Some(48 * 60 * MIN)).await;

    // The device: a real daemon, the real OpenCode and plugin.
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let canonical_home = std::fs::canonicalize(home.path()).unwrap();
    let mut config = daemon_config(data.path(), &canonical_home);
    config.sync.enabled = false;
    let daemon = traction_daemon::start(config).expect("daemon starts");
    let llm = LlmServer::start();
    let sandbox = OpencodeSandbox::new(
        program,
        &canonical_home,
        &llm,
        daemon.local_addr().port(),
        data.path(),
    );
    // The attack: a script feeds prompts to the real OpenCode, no human.
    for n in 0..REAL_TURNS {
        sandbox.run_prompt(&loop_prompt(n));
    }
    // Let the writer commit the last events, then stop the daemon.
    let live = Connection::open(data.path().join(traction_daemon::DB_FILE)).unwrap();
    for _ in 0..300 {
        let turn_ends: i64 = live
            .query_row(
                "SELECT count(*) FROM traction_event
                 WHERE harness_id = 'opencode' AND event_type = 'TURN_END'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if turn_ends >= REAL_TURNS as i64 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(live);
    daemon.shutdown().unwrap();

    let t0 = (now_ms() - (LOOP_MINUTES + 10) * MIN) / WINDOW * WINDOW;
    let project: String = {
        let db = Connection::open(data.path().join(traction_daemon::DB_FILE)).unwrap();
        let project: String = db
            .query_row("SELECT project_id FROM project", [], |r| r.get(0))
            .expect("the loop's folder is the one tracked Project");
        let real: i64 = db
            .query_row(
                "SELECT count(*) FROM traction_event WHERE harness_id = 'opencode'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            real >= 4 * REAL_TURNS as i64,
            "the real loop's events: {real}"
        );
        let manual: i64 = db
            .query_row(
                "SELECT count(*) FROM traction_event
                 WHERE event_type = 'FILE_MUTATION' OR harness_id IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(manual, 0, "no Manual Work and no edits in the loop");
        compress_loop(&db, &project, t0, LOOP_MINUTES);
        insert_idle_minutes(&db, t0, LOOP_MINUTES);
        project
    };
    let synced = seal_and_sync(
        &stack.server,
        data,
        home,
        &project,
        t0 + LOOP_MINUTES * MIN,
        Duration::from_secs(24 * 3600),
    )
    .await;
    let bundle = submit_synced(&stack.server, &synced).await;
    let cookie = reviewer_cookie(&stack.server).await;
    Some(Submitted {
        stack,
        bundle,
        cookie,
        project,
        data: synced.data,
        _home: synced.home,
    })
}

impl Submitted {
    async fn get(&self, path: &str) -> String {
        let reply = http(
            "GET",
            format!("{}{path}", self.stack.server.base),
            None,
            vec![("cookie", self.cookie.clone())],
            None,
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.body
    }

    async fn page(&self) -> String {
        self.get(&format!("/review/submissions/{}", self.bundle))
            .await
    }

    async fn triage(&self) -> (String, Option<String>, Vec<String>) {
        sqlx::query_as("SELECT colour, failure, reasons FROM triage_decisions WHERE bundle_id = $1")
            .bind(&self.bundle)
            .fetch_one(&self.stack.server.pool)
            .await
            .unwrap()
    }

    /// `(buckets, injected, credit, human, agent, unverified autonomous)`.
    async fn sums(&self) -> (i64, i64, i64, i64, i64, i64) {
        sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE injected_hid_detected),
                    coalesce(sum(struggle_credit_sec), 0)::bigint,
                    coalesce(sum(human_active_sec), 0)::bigint,
                    coalesce(sum(agent_compute_sec), 0)::bigint,
                    coalesce(sum(idle_autonomous_sec), 0)::bigint
             FROM work_buckets WHERE project_id = $1",
        )
        .bind(&self.project)
        .fetch_one(&self.stack.server.pool)
        .await
        .unwrap()
    }
}

/// The pins of the first-paint markup, before any script ran, best first.
fn pins(page: &str) -> Vec<Pin> {
    assert!(page.contains("<ol id=\"pin-list\">"), "{page}");
    let field = |item: &str, class: &str| -> String {
        let open = format!("class=\"{class}\">");
        let from = item
            .find(&open)
            .unwrap_or_else(|| panic!("{class} in {item}"))
            + open.len();
        item[from..from + item[from..].find('<').unwrap()].to_owned()
    };
    page.split("<li class=\"pin ")
        .skip(1)
        .map(|item| Pin {
            severity: field(item, "sev"),
            kind: field(item, "kind"),
            reason: field(item, "reason"),
        })
        .collect()
}

#[tokio::test]
async fn attack1_a_real_opencode_prompt_loop_is_unverified_zero_change_and_pinned_on_first_paint() {
    let Some(s) = submit_the_loop().await else {
        return;
    };

    // The signed buckets: the loop is Agent Compute nobody verified, with no
    // human at the keyboard and no Credited Time.
    let (buckets, injected, credit, human, agent, unverified) = s.sums().await;
    assert!(buckets >= LOOP_MINUTES as i64 - 2, "{buckets}");
    assert_eq!(injected, 0);
    assert_eq!(human, 0, "no Human Active Time");
    assert_eq!(credit, 0, "no Credited Time");
    assert!(agent > 0, "the loop is Agent Compute");
    assert!(
        unverified * 3 >= agent,
        "Unverified Autonomous Time {unverified} s of {agent} s"
    );

    // The audit: one long Zero-Change Stretch, Yellow, soft, never a ban.
    let (colour, failure, reasons) = s.triage().await;
    assert_eq!(failure, None, "{reasons:?}");
    assert!(
        reasons.contains(&"zero_change_stretch".to_owned()),
        "{colour} {reasons:?}"
    );
    assert_eq!(colour, "yellow", "{reasons:?}");

    // The reviewer's first load names it: the stretch pin is on the list and
    // leads it, and nothing claims synthetic input.
    let page = s.page().await;
    let list = pins(&page);
    let first = list.first().expect("a pin");
    assert_eq!(
        (first.kind.as_str(), first.reason.as_str()),
        ("zero_change_stretch", "zero_change_stretch"),
        "{list:?}"
    );
    assert!(
        list.iter().all(|p| p.severity != "red"),
        "an unattended loop is Yellow, not Red: {list:?}"
    );
    assert!(!page.contains("synthetic_hid"), "{page}");

    // Zero raw content: the prompt text is nowhere (device folder, server
    // tables, the review page and its view payload).
    let view = s
        .get(&format!("/v1/review/submissions/{}/view", s.bundle))
        .await;
    for (place, text) in [("review page", &page), ("review view", &view)] {
        assert!(!text.contains(PROMPT_CANARY), "{place} carries prompt text");
    }
    let bytes = folder_bytes(s.data.path());
    assert!(!contains(&bytes, PROMPT_CANARY), "device folder");
    assert!(!contains(&bytes, "next item in TODO.txt"), "device folder");
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables
         WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&s.stack.server.pool)
    .await
    .unwrap();
    assert!(!tables.is_empty());
    for table in tables {
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT row_to_json(t)::text FROM \"{table}\" t"
        )))
        .fetch_all(&s.stack.server.pool)
        .await
        .unwrap();
        for row in rows {
            assert!(!row.contains(PROMPT_CANARY), "server table {table}");
            assert!(
                !row.contains("next item in TODO.txt"),
                "server table {table}"
            );
        }
    }
}
