//! The Claude Code transcript tailer: reads
//! `<claude config dir>/projects/<slug>/<session-id>.jsonl` as Claude Code
//! appends to it and hands the mapped events to the Router, through the
//! shared tail engine ([`crate::tail`]: watch, resume, first sight, lines).
//!
//! - **Logs.** Only files exactly one folder below `projects/` are
//!   transcripts: subagent transcripts (`<session>/subagents/*.jsonl`) are
//!   never read (`SubagentStart`/`SubagentStop` hooks cover subagents).
//! - **Pauses.** A recorded `/stop-track` or `/resume-track` goes to the
//!   Router in order with the events around it, so a pause typed while no
//!   hook could handle it is honoured on backfill.
//! - **Hints.** A `transcript_path` a hook reports is a hint, never trusted:
//!   it is read only when it canonicalizes to a `.jsonl` file exactly one
//!   folder below `projects/`. Anything else is ignored and never opened.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use super::transcript::{self, Line, LineError, ToolNames};
use crate::paths;
use crate::router::{RouterSender, TailedItem};
use crate::storage::TailerState;
use crate::symbol_index::SymbolIndexes;
use crate::tail::{self, LineAt, Messages, Source, TailThread};
use traction_core::HarnessId;

/// The folder under the Claude config folder that holds transcripts.
pub const PROJECTS_DIR: &str = "projects";
/// Sessions remembered as announced (`SESSION_START` sent) before the set
/// is cleared; the Router drops repeats anyway.
const MAX_ANNOUNCED_SESSIONS: usize = 65_536;

/// The tailer thread.
pub type TailerThread = TailThread;
/// Where the bus sends the `transcript_path` of every hook.
pub type TranscriptHints = tail::Hints;

/// A handle for hook-reported transcript paths.
pub fn hints(thread: &TailerThread) -> TranscriptHints {
    thread.hints(is_transcript_name)
}

/// Starts the tailer on `claude_dir` (see [`tail::start`]).
pub fn start(
    claude_dir: &Path,
    state: TailerState,
    router: RouterSender,
    symbols: SymbolIndexes,
) -> io::Result<TailerThread> {
    let projects = paths::canonical_or_lexical(claude_dir).join(PROJECTS_DIR);
    let source = Transcripts {
        symbols,
        announced: HashSet::new(),
    };
    tail::start(source, &projects, state, router)
}

struct Transcripts {
    /// File-name indexes, for `repo_symbol_hits`.
    symbols: SymbolIndexes,
    /// Sessions whose `SESSION_START` was sent this run.
    announced: HashSet<String>,
}

impl Source for Transcripts {
    type File = ToolNames;

    const HARNESS: HarnessId = HarnessId::ClaudeCode;
    const THREAD: &'static str = "traction-claude-tailer";
    const MESSAGES: Messages = Messages {
        no_watcher: "the OS file watcher could not start; Claude transcripts are not tailed",
        root_unwatchable: "cannot watch the Claude projects folder; transcripts are not tailed",
        folder_unwatchable: "cannot watch a Claude project folder; its transcripts may be read late",
        line_too_long: "skipped an over-long Claude transcript line (reason: line_too_long)",
    };
    const MAX_DEPTH: usize = 2;

    fn is_log(&self, relative: &Path) -> bool {
        relative.components().count() == 2 && is_transcript_name(relative)
    }

    fn map_line(
        &mut self,
        tools: &mut ToolNames,
        line: &[u8],
        _at: LineAt<'_>,
        pending: &mut Vec<TailedItem>,
    ) -> Result<(), &'static str> {
        match transcript::map_line(line, tools, &self.symbols) {
            Ok(None) => {}
            Ok(Some(Line::Pause(pause))) => pending.push(TailedItem::Pause(pause)),
            Ok(Some(Line::Events(mapped))) => {
                let first = &mapped.events[0];
                let session = first.session_id.clone().unwrap_or_default();
                if !self.announced.contains(&session) {
                    if self.announced.len() >= MAX_ANNOUNCED_SESSIONS {
                        self.announced.clear();
                    }
                    let start = transcript::session_start(first, &mapped.record_uuid);
                    pending.push(TailedItem::Event(Box::new(start)));
                    self.announced.insert(session);
                }
                let events = mapped.events.into_iter().map(Box::new);
                pending.extend(events.map(TailedItem::Event));
            }
            Err(error) => {
                return Err(match error {
                    LineError::InvalidJson => {
                        "skipped a malformed Claude transcript line (reason: invalid_json)"
                    }
                    LineError::UnexpectedShape => {
                        "skipped a malformed Claude transcript line (reason: unexpected_shape)"
                    }
                    LineError::BadTimestamp => {
                        "skipped a malformed Claude transcript line (reason: bad_timestamp)"
                    }
                });
            }
        }
        Ok(())
    }
}

fn is_transcript_name(path: &Path) -> bool {
    tail::has_extension(path, "jsonl")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn file(path: &Path) {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, b"{}\n").expect("file");
    }

    /// The transcript the tailer reads for a hook-reported `path`.
    fn accepted(projects: &Path, path: &Path) -> Option<std::path::PathBuf> {
        let source = Transcripts {
            symbols: SymbolIndexes::default(),
            announced: HashSet::new(),
        };
        tail::hint_target(projects, path, |rest| source.is_log(rest))
    }

    #[test]
    fn a_hinted_path_must_be_a_transcript_directly_under_projects() {
        let dir = tempfile::tempdir().expect("temp");
        let claude = paths::canonicalize(dir.path()).expect("canonical");
        let projects = claude.join(PROJECTS_DIR);
        let good = projects.join("-code-app").join("abc.jsonl");
        file(&good);
        assert_eq!(accepted(&projects, &good), Some(good.clone()));
        // The spelling a hook reports may carry `.` or `..`.
        let roundabout = projects
            .join("-code-app")
            .join("..")
            .join("-code-app/abc.jsonl");
        assert_eq!(accepted(&projects, &roundabout), Some(good));

        let outside = claude.join("elsewhere").join("abc.jsonl");
        file(&outside);
        let escaping = projects.join("..").join("elsewhere").join("abc.jsonl");
        let too_shallow = projects.join("abc.jsonl");
        file(&too_shallow);
        let too_deep = projects
            .join("-code-app")
            .join("abc")
            .join("subagents")
            .join("a.jsonl");
        file(&too_deep);
        let not_jsonl = projects.join("-code-app").join("abc.txt");
        file(&not_jsonl);
        let missing = projects.join("-code-app").join("missing.jsonl");
        for bad in [outside, escaping, too_shallow, too_deep, not_jsonl, missing] {
            assert_eq!(accepted(&projects, &bad), None, "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_projects_is_refused() {
        let dir = tempfile::tempdir().expect("temp");
        let claude = paths::canonicalize(dir.path()).expect("canonical");
        let projects = claude.join(PROJECTS_DIR);
        let secret = claude.join("elsewhere").join("abc.jsonl");
        file(&secret);
        let slug = projects.join("-code-app");
        fs::create_dir_all(&slug).expect("slug");
        std::os::unix::fs::symlink(&secret, slug.join("abc.jsonl")).expect("symlink");
        assert_eq!(accepted(&projects, &slug.join("abc.jsonl")), None);
    }
}
