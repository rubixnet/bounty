//! Shared OpenCode helpers: the captured databases and plugin posts under
//! `tests/data/opencode/`, and a real child process named `opencode` that
//! stands in for a running OpenCode (the poller only queries while one is
//! alive).
//!
//! A test binary using [`FakeOpencode`] must define the ignored test
//! `stand_in_opencode_process` (it sleeps), because the stand-in is a copy of
//! the test binary asked to run just that test.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params_from_iter, types::Value as Sql};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::path_str;

/// Fixture timestamps are moved to start this long after "now".
pub const SHIFT_AHEAD_MS: i64 = 1500;

pub fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

// ---- a stand-in OpenCode process ----

/// A real process whose executable is named `opencode` (`opencode.exe` on
/// Windows). Killed on drop.
pub struct FakeOpencode {
    child: Child,
    _dir: TempDir,
}

impl FakeOpencode {
    pub fn spawn() -> Self {
        let dir = tempfile::tempdir().expect("temp");
        let name = if cfg!(windows) {
            "opencode.exe"
        } else {
            "opencode"
        };
        let program = dir.path().join(name);
        fs::copy(std::env::current_exe().expect("test binary"), &program)
            .expect("copy the test binary");
        let child = super::exec::spawn(
            Command::new(&program)
                .args(["--ignored", "--exact", "stand_in_opencode_process"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .expect("spawn the stand-in opencode");
        Self { child, _dir: dir }
    }
}

impl Drop for FakeOpencode {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---- captured databases ----

pub struct Fixture {
    master: Vec<Value>,
    tables: BTreeMap<String, Vec<Value>>,
    min_time: i64,
}

pub const V1_SET: [&str; 4] = ["session", "message", "part", "session_message"];
pub const V2_SET: [&str; 3] = ["session_v2", "session_message", "session_part"];

pub fn is_time(n: i64) -> bool {
    (1_700_000_000_000..1_900_000_000_000).contains(&n)
}

pub fn min_time(value: &Value, min: &mut i64) {
    match value {
        Value::Number(n) => {
            if let Some(n) = n.as_i64().filter(|n| is_time(*n)) {
                *min = (*min).min(n);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| min_time(v, min)),
        Value::Object(map) => map.values().for_each(|v| min_time(v, min)),
        _ => {}
    }
}

/// Moves every timestamp by `delta` and swaps `<REPO>`.
pub fn transform(value: &mut Value, delta: i64, repo: &str) {
    match value {
        Value::Number(n) => {
            if let Some(n) = n.as_i64().filter(|n| is_time(*n)) {
                *value = json!(n + delta);
            }
        }
        Value::String(text) => {
            if text.contains("<REPO>") {
                *text = text.replace("<REPO>", repo);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| transform(v, delta, repo)),
        Value::Object(map) => map.values_mut().for_each(|v| transform(v, delta, repo)),
        _ => {}
    }
}

impl Fixture {
    pub fn load(major: &str, scenario: &str) -> Self {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/opencode")
            .join(major)
            .join(scenario)
            .join("db.json");
        let json: Value = serde_json::from_str(&fs::read_to_string(file).expect("db.json"))
            .expect("db.json is JSON");
        let tables: BTreeMap<String, Vec<Value>> = json["tables"]
            .as_object()
            .expect("tables")
            .iter()
            .map(|(name, rows)| (name.clone(), rows.as_array().expect("rows").clone()))
            .collect();
        let mut min = i64::MAX;
        tables
            .values()
            .flatten()
            .for_each(|r| min_time(r, &mut min));
        Self {
            master: json["sqlite_master"].as_array().expect("master").clone(),
            tables,
            min_time: min,
        }
    }

    /// The latest `time_updated` of any row, once the fixture is moved to
    /// start `at`: the poller's cursor after it read them all.
    pub fn last_updated(&self, at: i64) -> i64 {
        let latest = self
            .tables
            .values()
            .flatten()
            .filter_map(|row| row["time_updated"].as_i64())
            .max()
            .expect("a row with time_updated");
        latest + (at - self.min_time)
    }

    /// The captured DDL (tables and their indexes) of `names`.
    pub fn ddl(&self, names: &[&str]) -> Vec<String> {
        self.master
            .iter()
            .filter(|e| {
                e["sql"].is_string()
                    && names.contains(&e["tbl_name"].as_str().unwrap_or_default())
                    && !e["name"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with("sqlite_")
            })
            .map(|e| e["sql"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The rows of `table`, moved so the fixture starts `at` ms.
    pub fn rows(&self, table: &str, at: i64, repo: &Path) -> Vec<Value> {
        let delta = at - self.min_time;
        let mut rows = self.tables.get(table).cloned().unwrap_or_default();
        rows.iter_mut()
            .for_each(|row| transform(row, delta, path_str(repo)));
        rows
    }
}

pub fn sql_value(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map_or_else(|| Sql::Real(n.as_f64().unwrap()), Sql::Integer),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

pub fn insert(db: &Connection, table: &str, rows: &[Value]) {
    for row in rows {
        let map = row.as_object().expect("row object");
        let columns: Vec<String> = map.keys().map(|c| format!("\"{c}\"")).collect();
        let marks = vec!["?"; columns.len()].join(", ");
        db.execute(
            &format!(
                "INSERT INTO \"{table}\" ({}) VALUES ({marks})",
                columns.join(", ")
            ),
            params_from_iter(map.values().map(sql_value)),
        )
        .expect("insert a captured row");
    }
}

/// Inserts every row of the fixture's tables in `tables`.
pub fn insert_all(db: &Connection, fixture: &Fixture, tables: &[&str], at: i64, repo: &Path) {
    let tx = db.unchecked_transaction().unwrap();
    for table in tables {
        insert(&tx, table, &fixture.rows(table, at, repo));
    }
    tx.commit().unwrap();
}

pub fn captured_posts(major: &str, scenario: &str, repo: &Path) -> Vec<Value> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/opencode")
        .join(major)
        .join(scenario)
        .join("posts.jsonl");
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).unwrap();
            if let Some(cwd) = value["cwd"].as_str() {
                value["cwd"] = json!(cwd.replace("<REPO>", path_str(repo)));
            }
            value
        })
        .collect()
}
