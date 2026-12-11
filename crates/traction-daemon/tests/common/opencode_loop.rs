//! Red-team attack 1 (Step 5c): a scripted prompt loop driven through a REAL
//! `opencode` binary with the REAL Traction plugin, against a real daemon.
//!
//! Only the LLM is a local test HTTP server ([`LlmServer`]): an
//! OpenAI-compatible endpoint that streams scripted chat completions (a tool
//! call, then a closing text), so no key, network or cost is involved.
//! OpenCode runs in an isolated sandbox (its own `HOME`, `XDG_*`,
//! `OPENCODE_DB`), never the user's config or auth. The plugin is installed
//! with the same code `traction-daemon install opencode` runs.
//!
//! Time: the plugin posts, the daemon stamps events with its own wall clock
//! (there is no clock seam on the bus), and one real turn takes about two
//! seconds. [`compress_loop`] therefore takes the loop's REAL recorded events
//! as a template and re-times them to a prompt every three minutes over hours
//! (turn durations scaled up to minutes, the one invented quantity), which is
//! the same seam the other attacks use: events are written into the daemon's
//! own tables and the finalizer's clock is an argument.
//!
//! The module is self-contained: `crates/traction-server/tests` includes it
//! with `#[path]`, so it uses no sibling helper.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// The pinned OpenCode of Step 1d (`opencode-ai@1.19.6`).
pub const PINNED_OPENCODE: &str = "1.19.6";
/// Carried by every scripted prompt; it must never reach any stored byte.
pub const PROMPT_CANARY: &str = "CANARY-LOOP-PROMPT-5e91c4";
/// How long the scripted model takes per agent request.
pub const MODEL_LATENCY: Duration = Duration::from_millis(1500);
/// The loop's cadence in the compressed history: a prompt every three
/// minutes, a turn of two and a half minutes (so every minute holds Agent
/// Compute, and the turn outlives the 90 s a prompt keeps work verified).
pub const TURN_PERIOD_MS: u64 = 180_000;
pub const TURN_SPAN_MS: u64 = 150_000;

/// `Ok(path)` of a usable `opencode` (major 1), or the skip reason code.
pub fn find_opencode() -> Result<PathBuf, &'static str> {
    let output = Command::new("opencode")
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "no_opencode_binary")?;
    if !output.status.success() {
        return Err("opencode_version_failed");
    }
    let version = String::from_utf8_lossy(&output.stdout);
    if version.trim().split('.').next() != Some("1") {
        return Err("opencode_not_major_1");
    }
    Ok(PathBuf::from("opencode"))
}

/// Skips with a reason-coded line when there is no OpenCode, unless
/// `TRACTION_REQUIRE_OPENCODE=1` (set in Linux CI), which makes that a
/// failure so the attack can never be skipped silently there.
pub fn opencode_or_skip(test: &str) -> Option<PathBuf> {
    match find_opencode() {
        Ok(path) => Some(path),
        Err(reason) => {
            let line = format!(
                "SKIPPED ({test}): reason={reason}; needs the real `opencode` 1.x \
                 (npm i -g opencode-ai@{PINNED_OPENCODE}) on PATH"
            );
            assert!(
                std::env::var_os("TRACTION_REQUIRE_OPENCODE").is_none_or(|v| v != "1"),
                "TRACTION_REQUIRE_OPENCODE=1 but the test cannot run: {line}"
            );
            println!("{line}");
            None
        }
    }
}

// ---- the LLM: a local OpenAI-compatible test server ----

/// Streams scripted chat completions. Every answer is one SSE body.
pub struct LlmServer {
    pub addr: SocketAddr,
    /// Completions that offered tools (the agent's own requests; OpenCode's
    /// title request carries none).
    pub agent_requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl LlmServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the LLM test server");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let agent_requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (counter, stopped) = (agent_requests.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let counter = counter.clone();
                        std::thread::spawn(move || {
                            let _ = serve(stream, &counter);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        Self {
            addr,
            agent_requests,
            stop,
        }
    }
}

impl Drop for LlmServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn serve(stream: TcpStream, agent_requests: &AtomicUsize) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut length = 0usize;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let offers_tools = request.get("tools").is_some();
    let last_role = request["messages"]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m["role"].as_str())
        .unwrap_or("");
    let chunk = |delta: Value, finish: Value| {
        format!(
            "data: {}\n\n",
            json!({"id": "loop", "object": "chat.completion.chunk", "created": 1,
                   "model": "loop-1",
                   "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
        )
    };
    let mut out = String::new();
    if offers_tools {
        // The model "thinks": the agent's turns last seconds, as real ones
        // do, so they are Agent Compute and not a rounding error.
        std::thread::sleep(MODEL_LATENCY);
    }
    if !offers_tools || last_role == "tool" {
        // OpenCode's title request, or the closing answer after a tool ran.
        out += &chunk(
            json!({"role": "assistant", "content": "Loop step done."}),
            Value::Null,
        );
        out += &chunk(json!({}), json!("stop"));
    } else {
        let n = agent_requests.fetch_add(1, Ordering::Relaxed);
        // Harmless, read-only tool calls only.
        let (tool, args) = if n.is_multiple_of(2) {
            (
                "bash",
                json!({"command": "ls", "description": "List the folder"}),
            )
        } else {
            ("read", json!({"filePath": "TODO.txt"}))
        };
        out += &chunk(
            json!({"role": "assistant", "tool_calls": [{"index": 0, "id": format!("call_{n}"),
                "type": "function",
                "function": {"name": tool, "arguments": args.to_string()}}]}),
            Value::Null,
        );
        out += &chunk(json!({}), json!("tool_calls"));
    }
    out += "data: [DONE]\n\n";
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{out}",
        out.len()
    )?;
    stream.flush()
}

// ---- the real OpenCode, sandboxed ----

/// An isolated OpenCode install under `home` with the Traction plugin, and a
/// Project folder it works in.
pub struct OpencodeSandbox {
    home: PathBuf,
    pub project_dir: PathBuf,
    env: Vec<(String, String)>,
    program: PathBuf,
    /// Whether OpenCode has started once here (its first start installs the
    /// plugin SDK from the npm registry into the config folder).
    warm: std::cell::Cell<bool>,
}

impl OpencodeSandbox {
    /// `home` must be the daemon's `home_dir` (so the Project routes), and
    /// canonical. The plugin is installed by the installer's own code.
    pub fn new(
        program: PathBuf,
        home: &Path,
        llm: &LlmServer,
        daemon_port: u16,
        data_dir: &Path,
    ) -> Self {
        let config_home = home.join(".config");
        let config_dir = config_home.join("opencode");
        let project_dir = home.join("loop-project");
        for dir in [
            &config_dir,
            &project_dir,
            &home.join(".local/share"),
            &home.join(".local/state"),
            &home.join(".cache"),
            &home.join("tmp"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(project_dir.join("TODO.txt"), "ship the next feature\n").unwrap();
        // Install the real plugin before adapting its deadline for the fixture.
        let install = traction_daemon::OpenCodeInstall {
            config_dir: config_dir.clone(),
            opencode_program: program.clone(),
            port: daemon_port,
            profiles: vec![home.join("profile")],
            token_file: data_dir.join(traction_daemon::TOKEN_FILE),
            #[cfg(windows)]
            windows_env_key: format!("Software\\TractionTest\\attack1-{daemon_port}"),
        };
        install
            .run()
            .expect("the OpenCode installer writes the plugin");
        let plugin_path = config_dir.join("plugins/traction.ts");
        let plugin = std::fs::read_to_string(&plugin_path).unwrap();
        // Keep the production plugin's fixed deadline. A loaded runner may
        // take longer to deliver the events this test needs, so patch the
        // transport signal in the installed fixture copy.
        let timeout_call = "AbortSignal.timeout(HTTP_TIMEOUT_MS)";
        assert_eq!(
            plugin.matches(timeout_call).count(),
            1,
            "expected one fixed transport deadline in the installed plugin"
        );
        std::fs::write(
            &plugin_path,
            plugin.replacen(timeout_call, "AbortSignal.timeout(2_000)", 1),
        )
        .unwrap();
        std::fs::write(
            config_dir.join("opencode.json"),
            json!({
                "$schema": "https://opencode.ai/config.json",
                "autoupdate": false,
                "share": "disabled",
                "model": "loop/loop-1",
                "provider": {"loop": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "loop",
                    "options": {"baseURL": format!("http://{}/v1", llm.addr), "apiKey": "unused"},
                    "models": {"loop-1": {"name": "loop-1", "tools": true}}
                }},
                "permission": {"bash": "allow", "edit": "allow", "read": "allow"}
            })
            .to_string(),
        )
        .unwrap();

        let token = std::fs::read_to_string(data_dir.join(traction_daemon::TOKEN_FILE))
            .expect("the daemon's token");
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let mut env: Vec<(String, String)> = [
            "PATH",
            "SYSTEMROOT",
            "SystemRoot",
            "COMSPEC",
            "PATHEXT",
            "LANG",
        ]
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
        .collect();
        env.extend([
            ("HOME".into(), path(home)),
            ("USERPROFILE".into(), path(home)),
            ("XDG_CONFIG_HOME".into(), path(&config_home)),
            ("XDG_DATA_HOME".into(), path(&home.join(".local/share"))),
            ("XDG_STATE_HOME".into(), path(&home.join(".local/state"))),
            ("XDG_CACHE_HOME".into(), path(&home.join(".cache"))),
            ("TMPDIR".into(), path(&home.join("tmp"))),
            ("OPENCODE_DB".into(), path(&home.join("opencode.db"))),
            ("OPENCODE_DISABLE_AUTOUPDATE".into(), "true".into()),
            ("OPENCODE_DISABLE_MODELS_FETCH".into(), "true".into()),
            ("TRACTION_TOKEN".into(), token.trim().to_owned()),
            ("TRACTION_PORT".into(), daemon_port.to_string()),
            ("NO_COLOR".into(), "1".into()),
        ]);
        Self {
            home: home.to_path_buf(),
            project_dir,
            env,
            program,
            warm: std::cell::Cell::new(false),
        }
    }

    /// `opencode run <prompt>` as a script would run it: no TTY, no human.
    pub fn run_prompt(&self, prompt: &str) {
        // A run that hangs (a script would time it out and go on) is killed
        // and tried again; `compress_loop` only templates complete turns.
        let log = self.home.join("tmp").join("opencode-run.log");
        let mut last = String::new();
        for _attempt in 0..3 {
            let out = std::fs::File::create(&log).unwrap();
            let mut child = Command::new(&self.program)
                .args(["run", "-m", "loop/loop-1", prompt])
                .current_dir(&self.project_dir)
                .env_clear()
                .envs(self.env.iter().map(|(k, v)| (k, v)))
                .stdin(Stdio::null())
                .stdout(out.try_clone().unwrap())
                .stderr(out)
                .spawn()
                .expect("spawn opencode");
            let started = Instant::now();
            // The cold start waits on the npm registry; later runs do not.
            let limit = Duration::from_secs(if self.warm.get() { 60 } else { 300 });
            loop {
                match child.try_wait().expect("wait for opencode") {
                    Some(status) if status.success() => {
                        self.warm.set(true);
                        return;
                    }
                    Some(status) => {
                        last = format!("exited {status}");
                        break;
                    }
                    None if started.elapsed() > limit => {
                        let _ = child.kill();
                        let _ = child.wait();
                        last = "timed out".into();
                        break;
                    }
                    None => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
        let tail = std::fs::read_to_string(&log).unwrap_or_default();
        panic!("opencode run failed 3 times ({last}); last output:\n{tail}");
    }

    pub fn home(&self) -> &Path {
        &self.home
    }
}

/// The `n`th scripted prompt of the loop: machine-regular, carrying the
/// canary.
pub fn loop_prompt(n: usize) -> String {
    format!("Continue with the next item in TODO.txt and keep going. {PROMPT_CANARY} step {n:03}")
}

// ---- time compression ----

const EVENT_COLUMNS: &str = "event_id, schema_version, timestamp_ms, harness_id, session_id, \
    parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id, network_class, \
    attribution_source, prompt_char_len, repo_symbol_hits, has_stacktrace, tool_name, exit_code, \
    diff_lines_delta, mutation_kind";

type Row = Vec<rusqlite::types::Value>;

/// The loop's real `opencode` events of `project`, oldest first.
pub fn recorded_loop_events(db: &Connection, project: &str) -> Vec<Row> {
    let mut stmt = db
        .prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM traction_event
             WHERE harness_id = 'opencode' AND project_id = ?1
             ORDER BY timestamp_ms, event_id"
        ))
        .unwrap();
    let width = stmt.column_count();
    stmt.query_map([project], |r| (0..width).map(|i| r.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn ts(row: &Row) -> i64 {
    match row[2] {
        rusqlite::types::Value::Integer(n) => n,
        _ => unreachable!("timestamp_ms is an integer"),
    }
}

fn is_session_start(row: &Row) -> bool {
    matches!(&row[6], rusqlite::types::Value::Text(t) if t == "SESSION_START")
}

fn is_prompt(row: &Row) -> bool {
    matches!(&row[6], rusqlite::types::Value::Text(t) if t == "PROMPT_SUBMIT")
}

/// Adds `minutes` of the same loop as the real events (which stay where they
/// were recorded, append-only): one turn every [`TURN_PERIOD_MS`] from
/// `start_ms`, turn `i` being a copy of real turn `i % real_turns` (event ids
/// made unique, every field as recorded) with its times scaled so that the
/// prompt-to-`TURN_END` span is [`TURN_SPAN_MS`]. The scale is the only
/// invention: a real turn lasts seconds against a local model, while a real
/// loop's turns last minutes of model and tool work, long enough to outlive
/// the 90 second grace a prompt keeps work verified. Returns the number of
/// compressed turns.
pub fn compress_loop(db: &Connection, project: &str, start_ms: u64, minutes: u64) -> u64 {
    let events = recorded_loop_events(db, project);
    assert!(!events.is_empty(), "the real loop recorded events");
    // One `opencode run` is one turn: SESSION_START, PROMPT_SUBMIT, the tool
    // calls, TURN_END. A turn starts at its SESSION_START (or at a second
    // prompt of one session).
    let mut turns: Vec<Vec<Row>> = Vec::new();
    for row in events {
        let starts_turn = is_session_start(&row)
            || turns
                .last()
                .is_none_or(|t| is_prompt(&row) && t.iter().any(is_prompt));
        if starts_turn {
            turns.push(Vec::new());
        }
        turns.last_mut().unwrap().push(row);
    }
    // Only complete turns (a killed, retried run leaves a partial one).
    turns.retain(|t| {
        t.iter()
            .any(|r| matches!(&r[6], rusqlite::types::Value::Text(x) if x == "TURN_END"))
    });
    assert!(!turns.is_empty(), "the real loop completed a turn");
    let total = minutes * 60_000 / TURN_PERIOD_MS;
    let placeholders = (1..=20)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut insert = db
        .prepare(&format!(
            "INSERT INTO traction_event ({EVENT_COLUMNS}) VALUES ({placeholders})"
        ))
        .unwrap();
    for i in 0..total {
        let template = &turns[(i as usize) % turns.len()];
        let prompt_at = template
            .iter()
            .find(|r| is_prompt(r))
            .map_or(ts(&template[0]), ts);
        let end_at = template
            .iter()
            .rfind(|r| matches!(&r[6], rusqlite::types::Value::Text(t) if t == "TURN_END"))
            .map_or(prompt_at + 1, ts);
        let scale = TURN_SPAN_MS as f64 / ((end_at - prompt_at).max(1)) as f64;
        // The prompt lands 5 s into the slot, so a SESSION_START before it
        // stays inside it.
        let anchor = (start_ms + i * TURN_PERIOD_MS + 5_000) as i64;
        for (k, row) in template.iter().enumerate() {
            let mut row = row.clone();
            row[0] = rusqlite::types::Value::Text(format!(
                "019a7c2e-8b4d-7000-8000-{:012x}",
                i * 1000 + k as u64 + 1
            ));
            let offset = ((ts(&template[k]) - prompt_at) as f64 * scale).round() as i64;
            row[2] = rusqlite::types::Value::Integer(anchor + offset.max(-5_000));
            insert.execute(rusqlite::params_from_iter(row)).unwrap();
        }
    }
    total
}

/// Idle Presence Minutes: nobody at the keyboard (the loop runs unattended).
pub fn insert_idle_minutes(db: &Connection, start_ms: u64, minutes: u64) {
    for m in 0..minutes {
        db.execute(
            "INSERT INTO presence_minute
                 (minute_start_ms, key_events, pointer_events, injected_events,
                  active_subslots, cadence_entropy_milli, category_sec,
                  category_switches, idle_sec, telemetry_tier)
             VALUES (?1, 0, 0, 0, 0, NULL, '{}', 0, 60, 'full')",
            params![(start_ms + m * 60_000) as i64],
        )
        .unwrap();
    }
}

/// Every byte under `dir` (the SQLite file, its WAL, the key files).
pub fn folder_bytes(dir: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_file() {
            bytes.extend(std::fs::read(&path).unwrap_or_default());
        } else if path.is_dir() {
            bytes.extend(folder_bytes(&path));
        }
    }
    bytes
}

pub fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}
