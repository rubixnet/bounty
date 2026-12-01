//! The Codex Adapter (Codex CLI and Codex Desktop): a passive tailer of the
//! append-only rollout files Codex writes under `$CODEX_HOME/sessions/`,
//! through the shared tail engine ([`crate::tail`]). Nothing is installed
//! in Codex: no config change, no `notify` program, no wrapper.
//!
//! - **Logs.** Only files named `rollout-*.jsonl` anywhere under
//!   `sessions/` are read. Nothing else under `$CODEX_HOME` is ever opened,
//!   and no `*.sqlite` (or `-wal` / `-shm`) file is, even one under
//!   `sessions/`. Recompressed `rollout-*.jsonl.zst` files are never read.
//! - **Vanished files.** Codex recompresses rollouts older than 7 days to
//!   `.jsonl.zst`, removing the `.jsonl`: its offset row is dropped.
//! - [`rollout`]: one line, mapped to zero or more content-free events.

pub mod rollout;

use std::io;
use std::path::{Path, PathBuf};

use crate::router::{RouterSender, TailedItem};
use crate::storage::TailerState;
use crate::symbol_index::SymbolIndexes;
use crate::tail::{self, LineAt, Messages, Source, TailThread};
use rollout::RolloutState;
use traction_core::HarnessId;

/// The env var Codex reads to relocate its home folder.
pub const CODEX_HOME_ENV: &str = "CODEX_HOME";
/// The folder under the Codex home that holds rollouts.
pub const SESSIONS_DIR: &str = "sessions";
/// Rollouts sit in `sessions/YYYY/MM/DD/`; folders are scanned this deep.
const MAX_DEPTH: usize = 6;

/// The Codex home folder: `$CODEX_HOME` if set (and not empty), else
/// `~/.codex`. `None` when neither is known.
pub fn codex_home() -> Option<PathBuf> {
    match std::env::var_os(CODEX_HOME_ENV) {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => std::env::home_dir()
            .filter(|home| home.is_absolute())
            .map(|home| home.join(".codex")),
    }
}

/// Starts the rollout tailer on `<codex_home>/sessions`.
pub fn start(
    codex_home: &Path,
    state: TailerState,
    router: RouterSender,
    symbols: SymbolIndexes,
) -> io::Result<TailThread> {
    let sessions = crate::paths::canonical_or_lexical(codex_home).join(SESSIONS_DIR);
    tail::start(Rollouts { symbols }, &sessions, state, router)
}

struct Rollouts {
    /// File-name indexes, for `repo_symbol_hits`.
    symbols: SymbolIndexes,
}

impl Source for Rollouts {
    type File = RolloutState;

    /// One tailer reads both Codex CLI and Codex Desktop rollouts; its
    /// offsets and first start are keyed `codex-cli`.
    const HARNESS: HarnessId = HarnessId::CodexCli;
    const THREAD: &'static str = "traction-codex-tailer";
    const MESSAGES: Messages = Messages {
        no_watcher: "the OS file watcher could not start; Codex rollouts are not tailed",
        root_unwatchable: "cannot watch the Codex sessions folder; rollouts are not tailed",
        folder_unwatchable: "cannot watch a Codex sessions folder; its rollouts may be read late",
        line_too_long: "skipped an over-long Codex rollout line (reason: line_too_long)",
    };
    const FORGET_VANISHED: bool = true;
    const MAX_DEPTH: usize = MAX_DEPTH;

    fn is_log(&self, relative: &Path) -> bool {
        is_rollout_name(relative)
    }

    fn wants_first_line(&self, file: &RolloutState) -> bool {
        file.needs_session()
    }

    fn first_line(&mut self, file: &mut RolloutState, line: &[u8]) {
        file.learn(line);
    }

    fn map_line(
        &mut self,
        file: &mut RolloutState,
        line: &[u8],
        at: LineAt<'_>,
        out: &mut Vec<TailedItem>,
    ) -> Result<(), &'static str> {
        let mut events = Vec::new();
        let result = rollout::map_line(file, line, at, &self.symbols, &mut events);
        out.extend(
            events
                .into_iter()
                .map(|event| TailedItem::Event(Box::new(event))),
        );
        result
    }

    fn holding(&self, file: &RolloutState) -> bool {
        file.holding()
    }
}

/// `rollout-*.jsonl` (never `.jsonl.zst`, never `*.sqlite`).
fn is_rollout_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.starts_with("rollout-") && lower.ends_with(".jsonl")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rollout_jsonl_files_are_logs() {
        for good in [
            "2026/12/02/rollout-2026-12-02T00-25-36-01a2.jsonl",
            "rollout-x_01a2.jsonl",
        ] {
            assert!(is_rollout_name(Path::new(good)), "{good}");
        }
        for bad in [
            "2026/12/02/rollout-2026-12-02T00-25-36-01a2.jsonl.zst",
            "2026/12/02/state_5.sqlite",
            "rollout-x.sqlite",
            "rollout-x.sqlite-wal",
            "history.jsonl",
            "2026/12/02/notes.jsonl",
        ] {
            assert!(!is_rollout_name(Path::new(bad)), "{bad}");
        }
    }
}
