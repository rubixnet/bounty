//! The Codex Adapter (Codex CLI and Codex Desktop): a passive tailer of the
//! append-only rollout files Codex writes under `$CODEX_HOME/sessions/`,
//! through the shared tail engine ([`crate::tail`]). Nothing is installed
//! in Codex: no config change, no `notify` program, no wrapper.
//!
//! - **Logs.** Only files named `rollout-*.jsonl` in a dated directory under
//!   `sessions/` are read. Nothing else under `$CODEX_HOME` is ever opened,
//!   and no `*.sqlite` (or `-wal` / `-shm`) file is, even one under
//!   `sessions/`. Recompressed `rollout-*.jsonl.zst` files are never read.
//! - **Vanished files.** Codex recompresses rollouts older than 7 days to
//!   `.jsonl.zst`, removing the `.jsonl`: its offset row is dropped.
//! - [`rollout`]: one line, mapped to zero or more content-free events.

pub mod rollout;

use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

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
const MAX_DEPTH: usize = 4;
pub(crate) const LEGACY_SOURCE: &str = "codex-cli";
const EXTRA_HOMES_ENV: &str = "TRACTION_CODEX_EXTRA_HOMES";
const CONFIG_FILE: &str = "codex-homes.json";

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct HomesConfig {
    pub(crate) primary: Option<PathBuf>,
    pub(crate) extra: Vec<PathBuf>,
}

pub(crate) fn read_config(data_dir: &Path) -> io::Result<HomesConfig> {
    let Some(data_dir) = crate::paths::canonicalize(data_dir) else {
        return match data_dir.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(HomesConfig::default()),
            _ => Err(io::Error::other("unreadable Codex home configuration")),
        };
    };
    let file = match crate::contained::log(&data_dir, Path::new(CONFIG_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HomesConfig::default()),
        Err(error) => return Err(error),
    };
    const LIMIT: u64 = 64 * 1024;
    if !file.metadata()?.is_file() || !crate::contained::single_link(&file)? {
        return Err(io::Error::other("unsafe Codex home configuration"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("Codex home configuration is too large"));
    }
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

/// The Codex home folder: `$CODEX_HOME` if set (and not empty), else
/// `~/.codex`. `None` when neither is known.
pub(crate) fn codex_home(configured: Option<PathBuf>) -> Option<PathBuf> {
    match std::env::var_os(CODEX_HOME_ENV) {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => configured.or_else(|| {
            std::env::home_dir()
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".codex"))
        }),
    }
}

pub(crate) fn extra_homes(configured: Vec<PathBuf>) -> Vec<PathBuf> {
    parse_extra_homes(std::env::var_os(EXTRA_HOMES_ENV).as_deref(), configured)
}

fn parse_extra_homes(value: Option<&std::ffi::OsStr>, configured: Vec<PathBuf>) -> Vec<PathBuf> {
    match value {
        None => configured,
        Some(value) => std::env::split_paths(value)
            .filter(|path| !path.as_os_str().is_empty())
            .collect(),
    }
}

#[derive(Clone)]
pub(crate) struct Root {
    pub(crate) primary: bool,
    sessions: PathBuf,
}

pub(crate) enum Discovered {
    Root(Root),
    Unsafe,
    Duplicate,
}

pub(crate) fn discover(config: &crate::config::DaemonConfig) -> Vec<Discovered> {
    let mut sources: Vec<_> = config
        .codex_home
        .iter()
        .map(|p| (true, p))
        .chain(config.codex_extra_homes.iter().map(|p| (false, p)))
        .map(
            |(primary, home)| match validated_sessions(home, config.home_dir.as_deref()) {
                Some(sessions) => Discovered::Root(Root { primary, sessions }),
                None => Discovered::Unsafe,
            },
        )
        .collect();

    // Prefer the primary and then the outermost roots. An extra list reorder
    // cannot switch between nested roots, and diagnostics retain input order.
    let mut order: Vec<_> = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| match source {
            Discovered::Root(root) => {
                Some((!root.primary, root.sessions.components().count(), index))
            }
            _ => None,
        })
        .collect();
    order.sort_unstable();
    let mut accepted = Vec::<PathBuf>::new();
    for (_, _, index) in order {
        let Discovered::Root(root) = &sources[index] else {
            continue;
        };
        if accepted.iter().any(|other| {
            crate::paths::is_within(&root.sessions, other)
                || crate::paths::is_within(other, &root.sessions)
        }) {
            sources[index] = Discovered::Duplicate;
        } else {
            accepted.push(root.sessions.clone());
        }
    }
    sources
}

fn validated_sessions(home: &Path, user_home: Option<&Path>) -> Option<PathBuf> {
    if !home.is_absolute()
        || home.parent().is_none()
        || home.components().any(|part| part == Component::ParentDir)
        || home.to_str().is_none()
    {
        return None;
    }

    // Resolve spelling only after a no-redirect open. If the home is
    // offline, apply that rule to its nearest existing ancestor.
    let sessions = home.join(SESSIONS_DIR);
    for parent in sessions.ancestors() {
        match crate::contained::directory(parent, Path::new("")) {
            Ok(dir) => {
                let canonical = crate::paths::canonicalize(parent)?;
                let reopened = crate::contained::directory(&canonical, Path::new("")).ok()?;
                if crate::contained::file_identity(&dir, &dir.metadata().ok()?).ok()?
                    != crate::contained::file_identity(&reopened, &reopened.metadata().ok()?)
                        .ok()?
                {
                    return None;
                }
                let relative = sessions.strip_prefix(parent).ok()?;
                let sessions = if relative.as_os_str().is_empty() {
                    canonical
                } else {
                    canonical.join(relative)
                };
                if user_home.is_some_and(|user| {
                    let user = crate::paths::canonical_or_lexical(user);
                    sessions
                        .parent()
                        .is_some_and(|home| crate::paths::is_within(&user, home))
                }) {
                    return None;
                }
                return Some(sessions);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    None
}

impl Root {
    pub(crate) fn source_key(&self, secret: &crate::secret::DeviceSecret) -> String {
        Self::key_for(&self.sessions, secret)
    }

    pub(crate) fn key_for(sessions: &Path, secret: &crate::secret::DeviceSecret) -> String {
        let name = sessions.to_str().expect("validated UTF-8 root");
        #[cfg(windows)]
        let name = name.to_lowercase();
        crate::event_id::derived_event_id(&[b"codex-local-source", secret.bytes(), name.as_bytes()])
    }

    pub(crate) fn start(
        &self,
        source_key: String,
        state: TailerState,
        router: RouterSender,
        symbols: SymbolIndexes,
    ) -> io::Result<TailThread> {
        let namespace = (source_key != LEGACY_SOURCE).then(|| source_key.clone());
        let not_before_ms = namespace
            .as_ref()
            .and(state.started_ms.and_then(|ms| u64::try_from(ms).ok()));
        tail::start_source(
            Rollouts {
                symbols,
                namespace,
                not_before_ms,
            },
            &self.sessions,
            state,
            router,
            source_key,
        )
    }
}

struct Rollouts {
    symbols: SymbolIndexes,
    namespace: Option<String>,
    not_before_ms: Option<u64>,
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
    const STRICT_ROOT: bool = true;

    fn enroll(&mut self, started_ms: i64) {
        if self.namespace.is_some() {
            self.not_before_ms = u64::try_from(started_ms).ok();
        }
    }

    fn scan_folder(&self, relative: &Path) -> bool {
        date_folder(relative)
    }

    fn is_log(&self, relative: &Path) -> bool {
        relative
            .parent()
            .is_some_and(|parent| parent.components().count() == 3 && date_folder(parent))
            && is_rollout_name(relative)
    }

    fn wants_first_line(&self, file: &RolloutState) -> bool {
        file.needs_session()
    }

    fn first_line(&mut self, file: &mut RolloutState, line: &[u8]) {
        file.configure(self.namespace.as_deref(), self.not_before_ms);
        file.learn(line);
    }

    fn map_line(
        &mut self,
        file: &mut RolloutState,
        line: &[u8],
        at: LineAt<'_>,
        out: &mut Vec<TailedItem>,
    ) -> Result<(), &'static str> {
        file.configure(self.namespace.as_deref(), self.not_before_ms);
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

fn date_folder(path: &Path) -> bool {
    path.components().enumerate().all(|(i, part)| {
        let Some(name) = part.as_os_str().to_str() else {
            return false;
        };
        match i {
            0 => name.len() == 4 && name.bytes().all(|byte| byte.is_ascii_digit()),
            1 | 2 => {
                name.len() == 2
                    && name.bytes().all(|byte| byte.is_ascii_digit())
                    && name
                        .parse::<u8>()
                        .is_ok_and(|n| (1..=if i == 1 { 12 } else { 31 }).contains(&n))
            }
            _ => false,
        }
    })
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
    fn profile_json_and_native_path_lists_keep_spaces_and_drive_prefixes() {
        let paths: Vec<_> = if cfg!(windows) {
            [r"C:\Codex home", r"D:\Dev", r"C:\Third"]
        } else {
            ["/tmp/Codex home", "/tmp/dev", "/tmp/third"]
        }
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let joined = std::env::join_paths(&paths).unwrap();
        assert_eq!(parse_extra_homes(Some(&joined), vec![]), paths);
        assert!(parse_extra_homes(Some(std::ffi::OsStr::new("")), paths.clone()).is_empty());
        assert_eq!(parse_extra_homes(None, paths.clone()), paths);

        let tmp = tempfile::tempdir().unwrap();
        assert!(read_config(tmp.path()).unwrap().extra.is_empty());
        std::fs::write(
            tmp.path().join(CONFIG_FILE),
            serde_json::to_vec(&serde_json::json!({
                "primary": paths[0], "extra": &paths[1..],
            }))
            .unwrap(),
        )
        .unwrap();
        let config = read_config(tmp.path()).unwrap();
        assert_eq!(config.primary.as_ref(), paths.first());
        assert_eq!(config.extra, paths[1..]);
    }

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
