//! Seam 2: the Device Pause bus routes (`POST /v1/pause`, `POST /v1/resume`,
//! `GET /v1/pause`) through a real in-process daemon, on loopback HTTP and
//! (Unix) the bus socket. Same checks as every bus route: bearer token,
//! `Origin`, `Host` (HTTP only), body cap, method.

mod common;

use common::{BusCaller, BusResponse, TestDaemon, wall_ms};
use serde_json::{Value, json};
use traction_daemon::MAX_BODY_BYTES;

const HALF_HOUR_MS: i64 = 30 * 60 * 1000;
const TWO_HOURS_MS: i64 = 2 * 60 * 60 * 1000;

/// Every transport this OS serves, by name.
fn transports(daemon: &TestDaemon) -> Vec<(&'static str, BusCaller)> {
    let http = ("http", daemon.caller());
    #[cfg(unix)]
    let callers = vec![http, ("socket", daemon.socket_caller())];
    #[cfg(not(unix))]
    let callers = vec![http];
    callers
}

fn json_of(response: &BusResponse) -> Value {
    serde_json::from_str(&response.body).unwrap_or_else(|_| panic!("JSON body: {}", response.body))
}

fn pause(caller: &BusCaller, body: &str) -> BusResponse {
    caller.request("POST", "/v1/pause").body(body).send()
}

fn status(caller: &BusCaller) -> BusResponse {
    caller.request("GET", "/v1/pause").send()
}

fn resume(caller: &BusCaller) -> BusResponse {
    caller.request("POST", "/v1/resume").body("{}").send()
}

fn assert_rejected(response: &BusResponse, status: u16, code: &str, what: &str) {
    assert_eq!(response.status, status, "{what}: {}", response.body);
    assert_eq!(response.body, format!("{{\"error\":\"{code}\"}}"), "{what}");
}

#[test]
fn a_failed_device_pause_commit_reports_storage_failure_and_keeps_pause_active() {
    let daemon = TestDaemon::start();
    let caller = daemon.caller();
    let db = rusqlite::Connection::open(daemon.data_dir().join(traction_daemon::DB_FILE)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_pause BEFORE INSERT ON device_pause
         BEGIN SELECT RAISE(ABORT, 'test storage failure'); END;",
    )
    .unwrap();

    assert_rejected(
        &pause(&caller, r#"{"for":null}"#),
        503,
        "pause_storage_failed",
        "pause",
    );
    assert_eq!(json_of(&status(&caller))["paused"], true);
    let count = || {
        db.query_row("SELECT count(*) FROM device_pause", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(count(), 0);
    db.execute_batch("DROP TRIGGER reject_pause").unwrap();

    assert_eq!(pause(&caller, r#"{"for":null}"#).status, 200);
    assert_eq!(count(), 1);
}

#[test]
fn pause_30m_replies_with_both_times_and_status_and_resume_agree() {
    let daemon = TestDaemon::start();
    for (name, caller) in transports(&daemon) {
        let before = wall_ms();
        let paused = pause(&caller, r#"{"for":"30m"}"#);
        let after = wall_ms();

        assert_eq!(paused.status, 200, "{name}: {}", paused.body);
        assert_eq!(paused.header("content-type"), Some("application/json"));
        let reply = json_of(&paused);
        assert_eq!(reply["paused"], true, "{name}");
        let from = reply["from_ms"].as_i64().expect("from_ms");
        assert!((before..=after).contains(&from), "{name}: {from}");
        assert_eq!(reply["until_ms"], json!(from + HALF_HOUR_MS), "{name}");
        assert_eq!(reply.as_object().expect("object").len(), 3, "{name}");

        let seen = json_of(&status(&caller));
        assert_eq!(seen, reply, "{name}: status mirrors the pause reply");

        let resumed = resume(&caller);
        assert_eq!(resumed.status, 200, "{name}: {}", resumed.body);
        assert_eq!(resumed.body, r#"{"paused":false}"#, "{name}");
        assert_eq!(status(&caller).body, r#"{"paused":false}"#, "{name}");
        // Resume is idempotent.
        assert_eq!(resume(&caller).body, r#"{"paused":false}"#, "{name}");
    }
}

#[test]
fn pause_2h_and_pause_until_resume() {
    let daemon = TestDaemon::start();
    for (name, caller) in transports(&daemon) {
        let two = json_of(&pause(&caller, r#"{"for":"2h"}"#));
        let from = two["from_ms"].as_i64().expect("from_ms");
        assert_eq!(two["until_ms"], json!(from + TWO_HOURS_MS), "{name}");

        // Replaces the end of the running pause; `null` = until Resume.
        let open = json_of(&pause(&caller, r#"{"for":null}"#));
        assert_eq!(open["paused"], true, "{name}");
        assert_eq!(open["until_ms"], Value::Null, "{name}");
        assert!(open["from_ms"].as_i64().is_some(), "{name}");
        assert_eq!(json_of(&status(&caller)), open, "{name}");

        resume(&caller);
    }
}

#[test]
fn an_unknown_duration_or_malformed_body_is_400_and_pauses_nothing() {
    let daemon = TestDaemon::start();
    for (name, caller) in transports(&daemon) {
        for body in [
            r#"{"for":"1h"}"#,
            r#"{"for":"30M"}"#,
            r#"{"for":"30m "}"#,
            r#"{"for":""}"#,
            r#"{"for":"0m"}"#,
            r#"{"for":"9999999h"}"#,
        ] {
            let response = pause(&caller, body);
            assert_rejected(
                &response,
                400,
                "invalid_duration",
                &format!("{name} {body}"),
            );
        }
        for body in [
            "",
            "not json",
            "[]",
            r#"{"for":30}"#,
            r#"{"for":true}"#,
            r#"{"for":["30m"]}"#,
            r#"{"for":"30m","extra":1}"#,
            r#"{"until_ms":5}"#,
            // An absent `for` is not `null`: only `null` means until Resume.
            "{}",
        ] {
            let response = pause(&caller, body);
            assert_rejected(
                &response,
                400,
                "malformed_pause",
                &format!("{name} {body:?}"),
            );
        }
        assert_eq!(status(&caller).body, r#"{"paused":false}"#, "{name}");
    }
}

#[test]
fn every_refusal_applies_to_every_pause_route_and_changes_nothing() {
    let daemon = TestDaemon::start();
    // (method, path, body): all three routes.
    let routes = [
        ("POST", "/v1/pause", r#"{"for":"30m"}"#),
        ("POST", "/v1/resume", "{}"),
        ("GET", "/v1/pause", ""),
    ];
    for (name, caller) in transports(&daemon) {
        let mut wrong = caller.token().to_owned();
        let last = wrong.pop().expect("non-empty token");
        wrong.push(if last == 'a' { 'b' } else { 'a' });

        for (method, path, body) in routes {
            let at = format!("{name} {method} {path}");
            let missing = caller
                .request(method, path)
                .without_header("Authorization")
                .body(body)
                .send();
            assert_rejected(&missing, 401, "unauthorized", &format!("{at} no token"));
            let bad = caller
                .request(method, path)
                .header("Authorization", &format!("Bearer {wrong}"))
                .body(body)
                .send();
            assert_rejected(&bad, 401, "unauthorized", &format!("{at} wrong token"));

            let own = format!("http://127.0.0.1:{}", caller.port());
            for origin in ["http://evil.example", "null", "https://127.0.0.1:1"] {
                let response = caller
                    .request(method, path)
                    .header("Origin", origin)
                    .body(body)
                    .send();
                assert_rejected(
                    &response,
                    403,
                    "forbidden_origin",
                    &format!("{at} {origin}"),
                );
            }
            // The daemon's own origin is allowed through (and acts).
            let own_origin = caller
                .request(method, path)
                .header("Origin", &own)
                .body(body)
                .send();
            assert_eq!(
                own_origin.status, 200,
                "{at} own origin: {}",
                own_origin.body
            );
            resume(&caller);

            let huge = "x".repeat(MAX_BODY_BYTES + 1);
            let big = caller.request(method, path).body(&huge).send();
            assert_rejected(&big, 413, "body_too_large", &format!("{at} body cap"));
        }
        // Wrong methods.
        for (method, path) in [
            ("GET", "/v1/resume"),
            ("PUT", "/v1/pause"),
            ("DELETE", "/v1/pause"),
            ("PUT", "/v1/resume"),
        ] {
            let response = caller.request(method, path).body("{}").send();
            assert_rejected(
                &response,
                405,
                "method_not_allowed",
                &format!("{name} {method} {path}"),
            );
        }
        let allow = caller.request("PUT", "/v1/pause").body("{}").send();
        assert_eq!(allow.header("allow"), Some("GET, POST"), "{name}");
        let allow = caller.request("GET", "/v1/resume").send();
        assert_eq!(allow.header("allow"), Some("POST"), "{name}");

        assert_eq!(status(&caller).body, r#"{"paused":false}"#, "{name}");
    }
}

#[test]
fn a_foreign_host_is_refused_on_http_for_every_pause_route() {
    let daemon = TestDaemon::start();
    let caller = daemon.caller();
    for (method, path, body) in [
        ("POST", "/v1/pause", r#"{"for":"30m"}"#),
        ("POST", "/v1/resume", "{}"),
        ("GET", "/v1/pause", ""),
    ] {
        for host in [
            "evil.example:80".to_owned(),
            format!("evil.example:{}", caller.port()),
            "127.0.0.1:9999".to_owned(),
            "127.0.0.1".to_owned(),
        ] {
            let response = caller
                .request(method, path)
                .header("Host", &host)
                .body(body)
                .send();
            assert_rejected(
                &response,
                403,
                "forbidden_host",
                &format!("{method} {path} {host}"),
            );
        }
        let no_host = caller
            .request(method, path)
            .without_header("Host")
            .body(body)
            .send();
        assert_eq!(no_host.status, 403, "{method} {path} without Host");
    }
    assert_eq!(status(&caller).body, r#"{"paused":false}"#);
}

#[cfg(unix)]
#[test]
fn the_socket_skips_only_the_host_check_for_the_pause_routes() {
    let daemon = TestDaemon::start();
    let caller = daemon.socket_caller();

    let foreign = caller
        .request("POST", "/v1/pause")
        .header("Host", "evil.example")
        .body(r#"{"for":"30m"}"#)
        .send();
    assert_eq!(foreign.status, 200, "{}", foreign.body);
    let no_host = caller
        .request("GET", "/v1/pause")
        .without_header("Host")
        .send();
    assert_eq!(no_host.status, 200, "{}", no_host.body);
    assert_eq!(json_of(&no_host)["paused"], true);
    // Token and Origin still apply.
    let origin = caller
        .request("POST", "/v1/resume")
        .header("Origin", "http://evil.example")
        .body("{}")
        .send();
    assert_rejected(&origin, 403, "forbidden_origin", "socket origin");
    assert_eq!(json_of(&status(&caller))["paused"], true);
}

#[test]
fn the_http_and_socket_transports_share_one_pause() {
    let daemon = TestDaemon::start();
    let http = daemon.caller();
    pause(&http, r#"{"for":"2h"}"#);
    #[cfg(unix)]
    {
        let socket = daemon.socket_caller();
        assert_eq!(json_of(&status(&socket)), json_of(&status(&http)));
        assert_eq!(json_of(&status(&socket))["paused"], true);
        assert_eq!(resume(&socket).body, r#"{"paused":false}"#);
    }
    #[cfg(not(unix))]
    resume(&http);
    assert_eq!(status(&http).body, r#"{"paused":false}"#);
    assert!(!daemon.device_status().paused);
}

#[test]
fn a_bus_pause_is_the_device_pause_the_router_enforces() {
    let daemon = TestDaemon::start();
    let caller = daemon.caller();
    pause(&caller, r#"{"for":"30m"}"#);
    let internal = daemon.device_status();
    assert!(internal.paused);
    assert_eq!(
        internal.until_ms.zip(internal.from_ms).map(|(u, f)| u - f),
        Some(HALF_HOUR_MS)
    );
    resume(&caller);
    assert!(!daemon.device_status().paused);
}
