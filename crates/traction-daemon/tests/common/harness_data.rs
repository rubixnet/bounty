//! Shared readers of the committed Claude Code and Codex fixtures
//! (`tests/data/claude-code`, `tests/data/codex`), placeholders replaced, plus
//! the file helpers the tailer tests use and RFC 3339 clock conversions.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::path_str;

/// Every scrub placeholder a Claude Code or Codex fixture can hold: `<REPO>`
/// by `repo`, the rest by folders under `home`.
fn substitutions(repo: &Path, home: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("<REPO>", path_str(repo).to_owned()),
        (
            "<CLAUDE_CONFIG_DIR>",
            path_str(&home.join(".claude")).to_owned(),
        ),
        (
            "<CLAUDE_TMP>",
            path_str(&home.join("claude-tmp")).to_owned(),
        ),
        ("<CODEX_HOME>", path_str(&home.join(".codex")).to_owned()),
        ("<HOME>", path_str(home).to_owned()),
        ("<TMP>", path_str(&home.join("tmp")).to_owned()),
        ("<HOST>", "host".to_owned()),
        ("<USER>", "user".to_owned()),
    ]
}

fn substitute(value: &mut Value, substitutions: &[(&str, String)]) {
    match value {
        Value::String(text) => {
            for (placeholder, replacement) in substitutions {
                *text = text.replace(placeholder, replacement);
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| substitute(item, substitutions)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| substitute(item, substitutions)),
        _ => {}
    }
}

fn data(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(path)
}

/// The captured hook payloads of a Claude Code scenario, in arrival order.
pub fn claude_hooks(scenario: &str, repo: &Path, home: &Path) -> Vec<Value> {
    let mut files: Vec<PathBuf> = fs::read_dir(data(&format!("claude-code/{scenario}/hooks")))
        .expect("fixture folder")
        .map(|entry| entry.expect("fixture entry").path())
        .collect();
    files.sort();
    let subs = substitutions(repo, home);
    files
        .iter()
        .map(|file| {
            let mut value: Value =
                serde_json::from_slice(&fs::read(file).expect("read fixture")).expect("JSON");
            substitute(&mut value, &subs);
            value
        })
        .collect()
}

/// The captured transcript lines of a Claude Code scenario.
pub fn claude_transcript(scenario: &str, repo: &Path, home: &Path) -> Vec<Value> {
    let subs = substitutions(repo, home);
    fs::read_to_string(data(&format!("claude-code/{scenario}/transcript.jsonl")))
        .expect("fixture transcript")
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).expect("fixture line is JSON");
            substitute(&mut value, &subs);
            value
        })
        .collect()
}

/// The session ID of a transcript's lines.
pub fn claude_session(lines: &[Value]) -> String {
    lines
        .iter()
        .find_map(|line| line["sessionId"].as_str().map(str::to_owned))
        .expect("a line with a sessionId")
}

/// `<claude dir>/projects/<slug>/<session>.jsonl` for `repo` (folders created).
pub fn claude_transcript_path(home: &Path, repo: &Path, session: &str) -> PathBuf {
    let slug: String = path_str(repo)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let folder = home.join(".claude").join("projects").join(slug);
    fs::create_dir_all(&folder).expect("project slug folder");
    folder.join(format!("{session}.jsonl"))
}

/// The captured rollout of a Codex scenario: file name and lines.
pub fn codex_rollout(scenario: &str, repo: &Path, home: &Path) -> (String, Vec<String>) {
    let folder = data(&format!("codex/{scenario}/rollouts"));
    let file = fs::read_dir(&folder)
        .expect("fixture rollouts")
        .map(|entry| entry.expect("entry").path())
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .expect("a rollout");
    let subs = substitutions(repo, home);
    let lines = fs::read_to_string(&file)
        .expect("fixture rollout")
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).expect("fixture line is JSON");
            substitute(&mut value, &subs);
            value.to_string()
        })
        .collect();
    let name = file.file_name().unwrap().to_str().unwrap().to_owned();
    (name, lines)
}

/// `$CODEX_HOME/sessions/2026/12/02/`, created, under the fake home.
pub fn codex_day_folder(home: &Path) -> PathBuf {
    // Per component, so the path string matches the stored one on Windows.
    let dir = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("12")
        .join("02");
    fs::create_dir_all(&dir).expect("day folder");
    dir
}

/// Appends `lines` (one per line) to `path`, creating it, and closes the file
/// as the Harnesses do.
pub fn append_lines(path: &Path, lines: &[String]) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open file");
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    file.write_all(&bytes).expect("append");
}

/// Unix milliseconds of an RFC 3339 UTC `YYYY-MM-DDTHH:MM:SS.mmmZ` stamp.
pub fn parse_iso(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut d = date.split('-').map(|n| n.parse::<i64>());
    let (year, month, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let (clock, millis) = time.split_once('.').unwrap_or((time, "0"));
    let mut t = clock.split(':').map(|n| n.parse::<i64>());
    let (hour, minute, second) = (t.next()?.ok()?, t.next()?.ok()?, t.next()?.ok()?);
    let millis: i64 = format!("{millis:0<3}")[..3].parse().ok()?;
    // days-from-civil
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

/// RFC 3339 UTC text of Unix milliseconds (civil-from-days).
pub fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        in_day % 1000
    )
}
