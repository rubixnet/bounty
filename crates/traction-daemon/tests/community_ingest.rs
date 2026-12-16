mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use common::{TestDaemon, event_id, stored_event_count, wall_ms};
use serde_json::{Value, json};

fn community_event(n: u32) -> Value {
    json!({
        "schema_version": 1,
        "event_id": event_id(n),
        "timestamp_ms": wall_ms(),
        "harness_id": "community",
        "session_id": "org.example.local-assistant:session-1",
        "event_type": "SESSION_START",
        "network_class": "local_model",
        "attribution_source": "community_adapter",
        "metrics_only": {}
    })
}

fn cli(daemon: &TestDaemon, data_dir: &Path, body: &[u8]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_traction-daemon"));
    cmd.args(["ingest", "--data-dir"])
        .arg(data_dir)
        .arg("--port")
        .arg(daemon.addr().port().to_string());
    #[cfg(unix)]
    cmd.arg("--socket-path").arg(
        daemon
            .data_dir()
            .join(traction_daemon::DATA_DIR_SOCKET_FILE),
    );

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    child.wait_with_output().unwrap()
}

fn assert_cli_refusal(output: Output, reason: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim_end(),
        format!("traction-daemon: {reason}")
    );
}

#[test]
fn an_adapter_event_routes_to_its_project_and_persists_once_across_retries() {
    let mut daemon = TestDaemon::start();
    let root = common::fixtures::folder(&daemon.home().join("local-assistant-project"), &[]);
    let mut event = community_event(1);
    event["cwd"] = json!(root);
    event["project_id"] = json!(format!("dir:{}", "0".repeat(64)));
    let body = event.to_string();

    let output = cli(&daemon, daemon.data_dir(), body.as_bytes());
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "accepted");
    let moved = common::fixtures::folder(&daemon.home().join("second-project"), &[]);
    let mut changed = community_event(2);
    changed["event_type"] = json!("CWD_CHANGE");
    changed["cwd"] = json!(moved);
    assert_eq!(daemon.caller().post_event(&changed.to_string()).status, 202);
    assert_eq!(daemon.caller().post_event(&body).status, 202);

    daemon = daemon.restart();
    assert_eq!(daemon.caller().post_event(&body).status, 202);
    let expected_project = daemon.dir_id(&root);
    let db = daemon.shutdown_and_open_db();
    assert_eq!(stored_event_count(&db), 2);
    let last_cwd = db
        .query_row(
            "SELECT last_cwd FROM session WHERE harness_id = 'community'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    assert_eq!(last_cwd, common::path_str(&moved));
    let row: (String, i64, String, String, String) = db
        .query_row(
            "SELECT event_id, schema_version, project_id, harness_id, attribution_source
             FROM traction_event WHERE event_id = ?1",
            [event_id(1)],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        row,
        (
            event_id(1),
            1,
            expected_project,
            "community".into(),
            "community_adapter".into()
        )
    );
}

#[test]
fn a_community_turn_respects_device_pause_and_the_watcher_keeps_ownership() {
    let mut daemon = TestDaemon::start_with(common::fast_watcher);
    let root = common::fixtures::folder(&daemon.home().join("watch-project"), &[]);
    let caller = daemon.caller();
    assert_eq!(caller.register_project(&root).status, 200);

    // The watcher attaches on registration.
    std::thread::sleep(Duration::from_millis(500));

    for (n, event_type) in [(1, "PROMPT_SUBMIT"), (2, "TOOL_PRE")] {
        let mut event = community_event(n);
        event["cwd"] = json!(root);
        event["event_type"] = json!(event_type);
        assert_eq!(caller.post_event(&event.to_string()).status, 202);
    }
    std::fs::write(root.join("during.txt"), "edit during a community turn").unwrap();
    let mutations = daemon.wait_for_mutations(1);
    assert_eq!(mutations[0].attribution_source, "file_watcher");
    assert_eq!(mutations[0].network_class, "manual");
    assert!(mutations[0].harness_id.is_none());

    assert!(daemon.pause_device(None).paused);
    assert_eq!(
        caller.post_event(&community_event(3).to_string()).status,
        202
    );
    let db = daemon.shutdown_and_open_db();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM traction_event WHERE attribution_source = 'community_adapter'
             AND event_type = 'STOP_FAILURE'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM traction_event WHERE event_id = ?1",
            [event_id(3)],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
}

#[test]
fn cli_and_http_refuse_invalid_or_nonpublic_events_without_echoing_input() {
    let mut daemon = TestDaemon::start();
    let valid = community_event(1);
    let with = |field: &str, value: Value| {
        let mut event = valid.clone();
        event[field] = value;
        event
    };
    let mut mutation = with("event_type", json!("FILE_MUTATION"));
    mutation["harness_id"] = Value::Null;
    mutation["session_id"] = Value::Null;
    mutation["attribution_source"] = json!("file_watcher");
    mutation["network_class"] = json!("manual");
    mutation["metrics_only"] = json!({"mutation_kind":"modified"});

    for (event, reason) in [
        (
            with("schema_version", json!(2)),
            "unsupported_schema_version",
        ),
        (
            with("harness_id", json!("opencode")),
            "invalid_community_identity",
        ),
        (
            with("attribution_source", json!("harness_hook")),
            "invalid_community_identity",
        ),
        (
            with("session_id", json!("example-session")),
            "invalid_community_session_id",
        ),
        (
            with("session_id", json!("org..example:session")),
            "invalid_community_session_id",
        ),
        (
            with("parent_orchestrator_id", json!("example-parent")),
            "unexpected_community_parent",
        ),
        (
            with("network_class", json!("manual")),
            "invalid_community_network_class",
        ),
        (
            with("prompt", json!("private example prompt")),
            "malformed_event",
        ),
        (
            with("metrics_only", json!({"stdout":"private example output"})),
            "malformed_event",
        ),
        (
            with("attribution_source", json!("file_watcher")),
            "unexpected_file_watcher",
        ),
        (
            with("timestamp_ms", json!(u64::MAX)),
            "integer_out_of_range",
        ),
        (mutation, "external_file_mutation"),
    ] {
        let body = event.to_string();
        let reply = daemon.caller().post_event(&body);
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error": reason}).to_string());
        assert_cli_refusal(cli(&daemon, daemon.data_dir(), body.as_bytes()), reason);
    }
    let oversized = " ".repeat(16 * 1024 + 1);
    assert_eq!(daemon.caller().post_event(&oversized).status, 413);
    assert_cli_refusal(
        cli(&daemon, daemon.data_dir(), oversized.as_bytes()),
        "body_too_large",
    );

    let body = valid.to_string();
    let empty = tempfile::tempdir().unwrap();
    assert_cli_refusal(
        cli(&daemon, empty.path(), body.as_bytes()),
        "token_unavailable",
    );
    std::fs::write(empty.path().join("daemon.token"), "a".repeat(64)).unwrap();
    assert_cli_refusal(cli(&daemon, empty.path(), body.as_bytes()), "unauthorized");
    assert_eq!(stored_event_count(&daemon.shutdown_and_open_db()), 0);
    let unreachable = cli(&daemon, daemon.data_dir(), body.as_bytes());
    assert_eq!(unreachable.status.code(), Some(3));
    assert!(unreachable.stdout.is_empty());
    assert_eq!(
        String::from_utf8(unreachable.stderr).unwrap().trim_end(),
        "traction: daemon_unreachable"
    );
}

#[test]
fn the_bus_preserves_transport_checks_for_community_events() {
    let mut daemon = TestDaemon::start();
    let body = community_event(1).to_string();
    let caller = daemon.caller();
    for (header, value, status, reason) in [
        ("Authorization", "Bearer wrong", 401, "unauthorized"),
        ("Origin", "http://example.org", 403, "forbidden_origin"),
        ("Host", "example.org", 403, "forbidden_host"),
    ] {
        let reply = caller
            .request("POST", "/v1/event")
            .header(header, value)
            .body(&body)
            .send();
        assert_eq!(reply.status, status);
        assert_eq!(reply.body, json!({"error": reason}).to_string());
    }
    #[cfg(unix)]
    {
        let socket = daemon.socket_caller();
        for (header, value, status) in [
            ("Authorization", "Bearer wrong", 401),
            ("Origin", "http://example.org", 403),
            ("Host", "example.org", 202),
        ] {
            let reply = socket
                .request("POST", "/v1/event")
                .header(header, value)
                .body(&body)
                .send();
            assert_eq!(reply.status, status);
        }
    }
    assert_eq!(
        stored_event_count(&daemon.shutdown_and_open_db()),
        if cfg!(unix) { 1 } else { 0 }
    );
}
