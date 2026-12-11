//! Seam A: the OpenCode plugin route (`POST /v1/hooks/opencode`) through a
//! real in-process daemon. Post streams are the real ones captured from
//! `opencode run` on OpenCode 1.19.6 (V1) and 2.4.3 (V2) in
//! `tests/data/opencode/` (placeholders swapped for temp paths).

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{BusResponse, MutationRow, TestDaemon, fast_watcher, fixtures, path_str};
use rusqlite::Connection;
use serde_json::{Value, json};
use traction_daemon::{OPENCODE_PLUGIN_PATH, WINDOW_CLOSE_GRACE};

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// The captured posts of `major`/`scenario`, `<REPO>` replaced by `repo`.
fn captured_posts(major: &str, scenario: &str, repo: &Path) -> Vec<Value> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/opencode")
        .join(major)
        .join(scenario)
        .join("posts.jsonl");
    fs::read_to_string(file)
        .expect("fixture posts")
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).expect("fixture line is JSON");
            if let Some(cwd) = value["cwd"].as_str() {
                value["cwd"] = json!(cwd.replace("<REPO>", path_str(repo)));
            }
            value
        })
        .collect()
}

fn post(daemon: &TestDaemon, payload: &Value) -> BusResponse {
    daemon
        .caller()
        .request("POST", OPENCODE_PLUGIN_PATH)
        .body(payload.to_string())
        .send()
}

/// Sends a post that must get the ordinary answer.
fn send(daemon: &TestDaemon, payload: &Value) {
    let response = post(daemon, payload);
    assert_eq!(
        (response.status, response.body.as_str()),
        (200, "{}"),
        "{payload}"
    );
}

fn replay_into(daemon: &TestDaemon, posts: &[Value]) {
    for payload in posts {
        // Distinct receive times, so storage order (by time) is post order.
        std::thread::sleep(Duration::from_millis(15));
        match payload["kind"].as_str().unwrap() {
            "pause" => assert_eq!(post(daemon, payload).body, r#"{"paused":true}"#),
            "resume" => assert_eq!(post(daemon, payload).body, r#"{"resumed":true}"#),
            _ => send(daemon, payload),
        }
    }
}

/// A post shaped like the plugin's.
fn plugin_post(kind: &str, session: &str, cwd: &Path, extra: Value) -> Value {
    let mut payload = json!({
        "major": 2,
        "ts": 1,
        "kind": kind,
        "session_id": session,
        "cwd": path_str(cwd),
    });
    for (key, value) in extra.as_object().expect("object").clone() {
        payload[key] = value;
    }
    payload
}

#[derive(Debug)]
struct Row {
    event_id: String,
    timestamp_ms: i64,
    session_id: String,
    parent: Option<String>,
    event_type: String,
    end_reason: Option<String>,
    cwd: String,
    project_id: String,
    model_id: Option<String>,
    network_class: String,
    attribution_source: String,
    prompt_char_len: Option<i64>,
    has_stacktrace: Option<i64>,
    tool_name: Option<String>,
    exit_code: Option<i64>,
}

/// Every stored non-mutation event in storage order.
fn stored(db: &Connection) -> Vec<Row> {
    let mut stmt = db
        .prepare(
            "SELECT event_id, timestamp_ms, session_id, parent_orchestrator_id, event_type,
                    end_reason, cwd, project_id, model_id, network_class, attribution_source,
                    prompt_char_len, has_stacktrace, tool_name, exit_code
             FROM traction_event WHERE event_type <> 'FILE_MUTATION' AND harness_id = 'opencode'
             ORDER BY timestamp_ms, event_id",
        )
        .unwrap();
    stmt.query_map([], |row| {
        Ok(Row {
            event_id: row.get(0)?,
            timestamp_ms: row.get(1)?,
            session_id: row.get(2)?,
            parent: row.get(3)?,
            event_type: row.get(4)?,
            end_reason: row.get(5)?,
            cwd: row.get(6)?,
            project_id: row.get(7)?,
            model_id: row.get(8)?,
            network_class: row.get(9)?,
            attribution_source: row.get(10)?,
            prompt_char_len: row.get(11)?,
            has_stacktrace: row.get(12)?,
            tool_name: row.get(13)?,
            exit_code: row.get(14)?,
        })
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

/// `TYPE[/end_reason][:tool][:xN]`.
fn shape(row: &Row) -> String {
    let mut text = row.event_type.clone();
    if let Some(reason) = &row.end_reason {
        text += &format!("/{reason}");
    }
    if let Some(tool) = &row.tool_name {
        text += &format!(":{tool}");
    }
    if let Some(code) = row.exit_code {
        text += &format!(":x{code}");
    }
    text
}

const SCENARIOS: &[(&str, &str, &[&str])] = &[
    (
        "v1",
        "normal-multi-tool",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:write",
            "TOOL_POST:write",
            "TOOL_PRE:bash",
            "TOOL_POST:bash:x0",
            "TURN_END/completed",
        ],
    ),
    (
        "v1",
        "tool-failure",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:bash",
            "TOOL_POST:bash:x1",
            "TOOL_PRE:read",
            "TOOL_FAIL:read",
            "TURN_END/completed",
        ],
    ),
    (
        "v1",
        "interrupted-turn",
        &["SESSION_START", "PROMPT_SUBMIT", "TOOL_PRE:bash"],
    ),
    (
        "v1",
        "api-error",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "STOP_FAILURE",
            "TURN_END/completed",
        ],
    ),
    (
        "v1",
        "two-turns",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TURN_END/completed",
            "PROMPT_SUBMIT",
            "TOOL_PRE:bash",
            "TOOL_POST:bash:x0",
            "TURN_END/completed",
        ],
    ),
    (
        "v1",
        "stop-resume-track",
        &["SESSION_START", "PROMPT_SUBMIT", "TURN_END/completed"],
    ),
    (
        "v2",
        "normal-multi-tool",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:write",
            "TOOL_POST:write",
            "TOOL_PRE:shell",
            "TOOL_POST:shell:x0",
            "TURN_END/completed",
        ],
    ),
    (
        "v2",
        "tool-failure",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:shell",
            "TOOL_POST:shell:x1",
            "TOOL_PRE:read",
            "TOOL_FAIL:read",
            "TURN_END/completed",
        ],
    ),
    (
        "v2",
        "interrupted-turn",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:shell",
            "TOOL_FAIL:shell",
            "TURN_END/aborted",
        ],
    ),
    (
        "v2",
        "api-error",
        &["SESSION_START", "PROMPT_SUBMIT", "STOP_FAILURE"],
    ),
    (
        // The repeated session_start (a second process) stores nothing.
        "v2",
        "two-turns",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TURN_END/completed",
            "PROMPT_SUBMIT",
            "TOOL_PRE:shell",
            "TOOL_POST:shell:x0",
            "TURN_END/completed",
        ],
    ),
    (
        "v2",
        "stop-resume-track",
        &["SESSION_START", "PROMPT_SUBMIT", "TURN_END/completed"],
    ),
    (
        // The markdown command won: its body was sent as a prompt.
        "v2",
        "command-collision",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TURN_END/completed",
            "PROMPT_SUBMIT",
        ],
    ),
];

#[test]
fn every_captured_scenario_maps_to_its_exact_event_sequence() {
    for &(major, scenario, expected) in SCENARIOS {
        let mut daemon = TestDaemon::start();
        let repo = fixtures::repo(&daemon.home().join("repo"), None);
        let posts = captured_posts(major, scenario, &repo);
        let session = posts[0]["session_id"].as_str().unwrap().to_owned();
        let from = now_ms();
        replay_into(&daemon, &posts);
        let to = now_ms();
        let db = daemon.shutdown_and_open_db();
        let rows = stored(&db);
        let actual: Vec<String> = rows.iter().map(shape).collect();
        assert_eq!(actual, expected, "{major}/{scenario}");
        let project = fixtures::git_id(&repo, None);
        for row in &rows {
            let label = format!("{major}/{scenario}: {row:?}");
            assert_eq!(row.session_id, session, "{label}");
            assert_eq!(row.attribution_source, "harness_plugin", "{label}");
            assert_eq!(row.network_class, "cloud_api", "{label}");
            assert_eq!(row.parent, None, "{label}");
            assert_eq!(row.project_id, project, "{label}");
            assert_eq!(row.cwd, path_str(&repo), "{label}");
            let ts = u64::try_from(row.timestamp_ms).unwrap();
            assert!((from..=to).contains(&ts), "receive time: {label}");
            let prompt = row.event_type == "PROMPT_SUBMIT";
            assert_eq!(row.prompt_char_len.is_some(), prompt, "{label}");
            assert_eq!(row.has_stacktrace.is_some(), prompt, "{label}");
            let model = (prompt && major == "v1").then_some(());
            assert_eq!(row.model_id.is_some(), model.is_some(), "{label}");
            assert!(!row.event_id.is_empty());
        }
    }
}

#[test]
fn a_v1_prompt_is_measured_without_its_surrounding_json_quotes() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    for major in ["v1", "v2"] {
        replay_into(&daemon, &captured_posts(major, "normal-multi-tool", &repo));
    }
    let db = daemon.shutdown_and_open_db();
    let lengths: Vec<i64> = stored(&db)
        .iter()
        .filter(|row| row.event_type == "PROMPT_SUBMIT")
        .map(|row| row.prompt_char_len.unwrap())
        .collect();
    // The same message text in both fixtures.
    assert_eq!(lengths.len(), 2);
    assert_eq!(lengths[0], lengths[1]);
    assert!(lengths[0] > 50);
}

#[test]
fn local_providers_parents_exit_codes_and_identifiers_follow_the_rules() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let cwd = repo.as_path();
    let posts = [
        plugin_post(
            "prompt",
            "local",
            cwd,
            json!({"prompt": "hi", "provider_id": "ollama", "model_id": "llama3:8b", "message_id": "m1"}),
        ),
        plugin_post(
            "prompt",
            "lmstudio",
            cwd,
            json!({"prompt": "hi", "provider_id": "lmstudio", "model_id": "x y"}),
        ),
        plugin_post(
            "prompt",
            "cloud",
            cwd,
            json!({"prompt": "hi", "provider_id": "anthropic", "model_id": "m".repeat(65)}),
        ),
        plugin_post(
            "session_start",
            "child",
            cwd,
            json!({"parent_session_id": "parent-1"}),
        ),
        plugin_post(
            "tool_post",
            "tools",
            cwd,
            json!({"call_id": "c1", "tool": "bash", "exit_code": 1.5}),
        ),
        plugin_post(
            "tool_post",
            "tools",
            cwd,
            json!({"call_id": "c2", "tool": "bad tool!", "exit_code": 127, "unknown": {"a": 1}}),
        ),
        plugin_post("permission", "tools", cwd, json!({})),
    ];
    for payload in &posts {
        std::thread::sleep(Duration::from_millis(15));
        send(&daemon, payload);
    }
    let db = daemon.shutdown_and_open_db();
    let rows = stored(&db);
    let by =
        |session: &str| -> Vec<&Row> { rows.iter().filter(|r| r.session_id == session).collect() };
    let local = by("local")[0];
    assert_eq!(local.network_class, "local_model");
    assert_eq!(local.model_id.as_deref(), Some("llama3:8b"));
    assert_eq!(by("lmstudio")[0].network_class, "local_model");
    assert_eq!(by("lmstudio")[0].model_id, None, "unsafe identifier");
    assert_eq!(by("cloud")[0].network_class, "cloud_api");
    assert_eq!(by("cloud")[0].model_id, None, "over 64 bytes");
    assert_eq!(by("child")[0].parent.as_deref(), Some("parent-1"));
    let tools = by("tools");
    assert_eq!(tools.len(), 3);
    assert_eq!(
        (tools[0].tool_name.as_deref(), tools[0].exit_code),
        (Some("bash"), None)
    );
    assert_eq!(
        (tools[1].tool_name.as_deref(), tools[1].exit_code),
        (None, Some(127))
    );
    assert_eq!(tools[2].event_type, "PERMISSION_REQUEST");
}

#[test]
fn an_unusable_post_gets_200_and_stores_nothing() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let bodies = [
        "not json".to_owned(),
        "{}".to_owned(),
        r#"{"kind":"prompt"}"#.to_owned(),
        plugin_post("nonsense", "s", &repo, json!({})).to_string(),
        plugin_post("tool_pre", "bad session!", &repo, json!({})).to_string(),
        plugin_post("tool_pre", "s", Path::new("relative"), json!({})).to_string(),
    ];
    for body in bodies {
        let response = daemon
            .caller()
            .request("POST", OPENCODE_PLUGIN_PATH)
            .body(body)
            .send();
        assert_eq!((response.status, response.body.as_str()), (200, "{}"));
    }
    let db = daemon.shutdown_and_open_db();
    assert!(stored(&db).is_empty());
}

#[test]
fn the_route_has_the_same_host_origin_and_token_checks_as_the_other_routes() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let caller = daemon.caller();
    let port = caller.port();
    let body = plugin_post("turn_end", "refused", &repo, json!({})).to_string();
    let path = OPENCODE_PLUGIN_PATH;
    let cases = [
        (
            caller
                .request("POST", path)
                .header("Host", &format!("evil.example:{port}")),
            403,
            "forbidden_host",
        ),
        (
            caller
                .request("POST", path)
                .header("Origin", "https://evil.example"),
            403,
            "forbidden_origin",
        ),
        (
            caller.request("POST", path).without_header("Authorization"),
            401,
            "unauthorized",
        ),
        (
            caller
                .request("POST", path)
                .header("Authorization", "Bearer wrong"),
            401,
            "unauthorized",
        ),
        (caller.request("GET", path), 405, "method_not_allowed"),
    ];
    for (request, status, code) in cases {
        let response = request.body(&body).send();
        assert_eq!(response.status, status, "{}", response.body);
        assert_eq!(response.body, format!("{{\"error\":\"{code}\"}}"));
    }
    let big = vec![b'a'; traction_daemon::MAX_PLUGIN_BODY_BYTES + 1];
    let response = caller.request("POST", path).body(big).send();
    assert_eq!(response.status, 413);
    let db = daemon.shutdown_and_open_db();
    assert!(stored(&db).is_empty());
}

#[test]
fn pause_and_resume_answer_and_drop_only_that_sessions_events_in_between() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let cwd = repo.as_path();
    let step = || std::thread::sleep(Duration::from_millis(10));
    let tool = |session: &str, call: &str| {
        plugin_post(
            "tool_pre",
            session,
            cwd,
            json!({"call_id": call, "tool": "bash"}),
        )
    };
    let answer = |kind: &str, session: &str| {
        let response = post(&daemon, &plugin_post(kind, session, cwd, json!({})));
        assert_eq!(response.status, 200);
        response.body
    };
    send(&daemon, &tool("a", "before"));
    step();
    assert_eq!(answer("pause", "a"), r#"{"paused":true}"#);
    let live = daemon.live_db();
    let persisted_end = || {
        live.query_row(
            "SELECT to_ms FROM session_pause WHERE harness_id = 'opencode' AND session_id = 'a'",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )
        .unwrap()
    };
    assert_eq!(
        persisted_end(),
        None,
        "the open span is stored before confirmation"
    );
    assert_eq!(
        answer("pause", "a"),
        r#"{"paused":true}"#,
        "a repeat is harmless"
    );
    step();
    send(&daemon, &tool("a", "during"));
    send(&daemon, &tool("b", "other"));
    step();
    assert_eq!(answer("resume", "a"), r#"{"resumed":true}"#);
    assert!(
        persisted_end().is_some(),
        "the stored pause closes before confirmation"
    );
    drop(live);
    step();
    send(&daemon, &tool("a", "after"));
    let db = daemon.shutdown_and_open_db();
    let rows = stored(&db);
    let seen: Vec<(String, Option<String>)> = rows
        .iter()
        .map(|r| (r.session_id.clone(), r.tool_name.clone()))
        .collect();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(
        rows.iter()
            .map(|r| r.session_id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "a"]
    );
    let spans: i64 = db
        .query_row(
            "SELECT count(*) FROM session_pause WHERE harness_id = 'opencode' AND session_id = 'a'
             AND to_ms IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(spans, 1);
}

#[test]
fn replaying_a_stream_twice_stores_each_tool_and_prompt_once() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let posts = captured_posts("v1", "normal-multi-tool", &repo);
    replay_into(&daemon, &posts);
    replay_into(&daemon, &posts);
    let db = daemon.shutdown_and_open_db();
    let count = |event_type: &str| {
        stored(&db)
            .iter()
            .filter(|r| r.event_type == event_type)
            .count()
    };
    assert_eq!(count("PROMPT_SUBMIT"), 1);
    assert_eq!(count("TOOL_PRE"), 2);
    assert_eq!(count("TOOL_POST"), 2);
    assert_eq!(count("SESSION_START"), 1, "one per session");
    assert_eq!(count("TURN_END"), 2, "turn ends have no deterministic id");
}

#[test]
fn a_tool_id_is_deterministic_per_phase_and_a_prompt_without_a_message_id_is_fresh() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let cwd = repo.as_path();
    for _ in 0..2 {
        send(
            &daemon,
            &plugin_post("tool_pre", "s", cwd, json!({"call_id": "c", "tool": "x"})),
        );
        send(
            &daemon,
            &plugin_post("tool_post", "s", cwd, json!({"call_id": "c", "tool": "x"})),
        );
        send(
            &daemon,
            &plugin_post("prompt", "s", cwd, json!({"prompt": "p"})),
        );
    }
    let db = daemon.shutdown_and_open_db();
    let rows = stored(&db);
    let ids = |t: &str| -> Vec<&str> {
        rows.iter()
            .filter(|r| r.event_type == t)
            .map(|r| r.event_id.as_str())
            .collect()
    };
    assert_eq!(ids("TOOL_PRE").len(), 1);
    assert_eq!(ids("TOOL_POST").len(), 1);
    assert_ne!(ids("TOOL_PRE"), ids("TOOL_POST"));
    assert_eq!(ids("PROMPT_SUBMIT").len(), 2);
}

#[test]
fn no_prompt_text_reaches_any_table_or_file_of_the_daemon() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    for &(major, scenario, _) in SCENARIOS {
        replay_into(&daemon, &captured_posts(major, scenario, &repo));
    }
    send(
        &daemon,
        &plugin_post(
            "prompt",
            "stack",
            &repo,
            json!({"prompt": "TRACTION-CANARY-X\nthread 'main' panicked at src/lib.rs:1"}),
        ),
    );
    let db = daemon.shutdown_and_open_db();
    for needle in [
        "TRACTION-CANARY",
        "Use your file tools",
        "panicked",
        "Reply with the phrase",
    ] {
        assert_eq!(common::sentinel_hits_in_tables(&db, needle), 0, "{needle}");
        common::assert_no_file_contains(daemon.data_dir(), needle);
    }
    let stack: Option<i64> = db
        .query_row(
            "SELECT has_stacktrace FROM traction_event WHERE session_id = 'stack'
             AND event_type = 'PROMPT_SUBMIT'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stack, Some(1));
}

fn mutations_after(daemon: &TestDaemon, count: usize) -> Vec<MutationRow> {
    daemon.wait_for_mutations(count)
}

#[test]
fn an_edit_in_a_tool_window_is_attributed_and_one_after_turn_end_is_manual_work() {
    let daemon = TestDaemon::start_with(fast_watcher);
    let root = fixtures::folder(&daemon.home().join("game"), &[]);
    let response = daemon.caller().register_project(&root);
    assert_eq!(response.status, 200, "{}", response.body);
    let project = serde_json::from_str::<Value>(&response.body).unwrap()["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // No readiness helper exists in tests/common: let the new watch settle, as tests/attribution.rs does.
    std::thread::sleep(Duration::from_millis(500));

    send(
        &daemon,
        &plugin_post(
            "prompt",
            "oc",
            &root,
            json!({"prompt": "go", "message_id": "m"}),
        ),
    );
    send(
        &daemon,
        &plugin_post(
            "tool_pre",
            "oc",
            &root,
            json!({"call_id": "c", "tool": "write"}),
        ),
    );
    fs::write(root.join("a.txt"), "by the agent").unwrap();
    send(
        &daemon,
        &plugin_post(
            "tool_post",
            "oc",
            &root,
            json!({"call_id": "c", "tool": "write"}),
        ),
    );
    let rows = mutations_after(&daemon, 1);
    assert_eq!(rows[0].project_id.as_deref(), Some(project.as_str()));
    assert_eq!(
        rows[0].harness_id.as_deref(),
        Some("opencode"),
        "{:?}",
        rows[0]
    );
    assert_eq!(rows[0].session_id.as_deref(), Some("oc"));
    assert_eq!(rows[0].network_class, "cloud_api");

    send(&daemon, &plugin_post("turn_end", "oc", &root, json!({})));
    let end = now_ms();
    let grace = u64::try_from(WINDOW_CLOSE_GRACE.as_millis()).unwrap();
    std::thread::sleep(Duration::from_millis(grace + 300));
    assert!(now_ms() > end + grace);
    fs::write(root.join("b.txt"), "by hand").unwrap();
    let rows = mutations_after(&daemon, 2);
    assert_eq!(rows[1].harness_id, None, "{:?}", rows[1]);
    assert_eq!(rows[1].session_id, None);
    assert_eq!(rows[1].network_class, "manual");
}

#[test]
fn a_local_model_session_keeps_local_model_on_its_tool_window_edits() {
    let daemon = TestDaemon::start_with(fast_watcher);
    let root = fixtures::folder(&daemon.home().join("local"), &[]);
    let response = daemon.caller().register_project(&root);
    assert_eq!(response.status, 200, "{}", response.body);
    // No readiness helper exists in tests/common: let the new watch settle, as tests/attribution.rs does.
    std::thread::sleep(Duration::from_millis(500));
    let prompt = json!({"prompt": "go", "message_id": "m", "provider_id": "ollama", "major": 1});
    send(&daemon, &plugin_post("prompt", "oc", &root, prompt));
    send(
        &daemon,
        &plugin_post(
            "tool_pre",
            "oc",
            &root,
            json!({"call_id": "c", "tool": "write"}),
        ),
    );
    fs::write(root.join("a.txt"), "by the local model").unwrap();
    send(
        &daemon,
        &plugin_post(
            "tool_post",
            "oc",
            &root,
            json!({"call_id": "c", "tool": "write"}),
        ),
    );
    let rows = mutations_after(&daemon, 1);
    assert_eq!(rows[0].session_id.as_deref(), Some("oc"), "{:?}", rows[0]);
    assert_eq!(rows[0].network_class, "local_model");
}

#[test]
fn a_bad_cwd_or_major_never_loses_a_pause_or_resume() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    for (kind, reply) in [
        ("pause", r#"{"paused":true}"#),
        ("resume", r#"{"resumed":true}"#),
    ] {
        for extra in [
            json!({"cwd": "relative/path"}),
            json!({"cwd": "x".repeat(5000)}),
            json!({"major": "two"}),
            json!({"major": {"a": 1}, "cwd": null}),
        ] {
            let mut payload = plugin_post(kind, "s", &repo, extra);
            if payload["cwd"].is_null() {
                payload.as_object_mut().unwrap().remove("cwd");
            }
            let response = post(&daemon, &payload);
            assert_eq!(
                (response.status, response.body.as_str()),
                (200, reply),
                "{payload}"
            );
        }
    }
    let db = daemon.shutdown_and_open_db();
    let spans: i64 = db
        .query_row(
            "SELECT count(*) FROM session_pause WHERE harness_id = 'opencode' AND session_id = 's'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(spans, 1);
}
