//! T3 contributes provenance; its child Harness remains the sole activity
//! source. A repo, executable name or numeric PID alone cannot link work.

mod platform;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::fmt::Write as _;
use traction_core::{HarnessId, TractionEvent};

use crate::secret::DeviceSecret;

const MAX_DEPTH: usize = 24;
pub(crate) const LIVE_LOG_MS: u64 = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Process {
    pid: u32,
    parent: u32,
    // Creation time in microseconds since the epoch. Linux converts the
    // native ticks and accounts for the resolution of the boot timestamp.
    born: u64,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Orchestrator {
    pid: u32,
    born: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PluginProcess {
    pub pid: u32,
    pub sent_ms: u64,
}

fn t3_name(name: &str) -> bool {
    matches!(name, "t3" | "t3.exe" | "T3 Code" | "T3 Code.exe")
}

fn is_child(harness: HarnessId, name: &str) -> bool {
    match harness {
        HarnessId::ClaudeCode => matches!(name, "claude" | "claude.exe"),
        HarnessId::CodexCli | HarnessId::CodexDesktop => matches!(name, "codex" | "codex.exe"),
        HarnessId::OpenCode => matches!(name, "opencode" | "opencode.exe"),
        HarnessId::Community => false,
    }
}

/// Check every edge's creation order (including Windows' stale PPIDs),
/// then reread the chain to catch exit, reparenting and PID reuse during
/// observation. Equal creation times leave the relationship unknown.
fn ancestor(
    child: Process,
    harness: HarnessId,
    read: impl Fn(u32) -> Option<Process>,
) -> Option<Orchestrator> {
    if !is_child(harness, &child.name) {
        return None;
    }
    let mut chain = vec![child];
    for _ in 0..MAX_DEPTH {
        let current = chain.last()?;
        if current.parent <= 1 {
            return None;
        }
        let parent = read(current.parent)?;
        if parent.born >= current.born {
            return None;
        }
        let found = t3_name(&parent.name);
        let identity = Orchestrator {
            pid: parent.pid,
            born: parent.born,
        };
        chain.push(parent);
        if found {
            return chain
                .iter()
                .all(|p| read(p.pid).as_ref() == Some(p))
                .then_some(identity);
        }
    }
    None
}

pub(crate) fn plugin_ancestor(hint: PluginProcess, received_ms: u64) -> Option<Orchestrator> {
    if hint.sent_ms > received_ms || received_ms - hint.sent_ms > LIVE_LOG_MS {
        return None;
    }
    let processes = platform::Processes::new()?;
    let child = processes.read(hint.pid)?;
    // A process born after the sender timestamp cannot have sent the post.
    if !processes.born_before(&child, hint.sent_ms) {
        return None;
    }
    ancestor(child, HarnessId::OpenCode, |pid| processes.read(pid))
}

/// Native JSONL evidence is the already-open file's device and inode.
/// Require a live writable descriptor for this exact file on a supported
/// child; read-only observers and ambiguous ownership give no evidence.
#[cfg(unix)]
pub(crate) fn log_ancestor(
    harness: HarnessId,
    identity: &str,
    observed_ms: u64,
) -> Option<Orchestrator> {
    let (device, inode) = identity.split_once(':')?;
    let file = (device.parse().ok()?, inode.parse().ok()?);
    let processes = platform::Processes::new()?;
    let mut found = None;
    for pid in processes.pids()? {
        let Some(child) = processes.read(pid) else {
            continue;
        };
        if !is_child(harness, &child.name)
            || !processes.born_before(&child, observed_ms)
            || !platform::writes_file(pid, file)
        {
            continue;
        }
        // A second writer is ambiguous even if it has no T3 ancestor.
        if found.is_some() {
            return None;
        }
        let parent = ancestor(child, harness, |pid| processes.read(pid))?;
        if !platform::writes_file(pid, file) {
            return None;
        }
        found = Some(parent);
    }
    found
}

#[cfg(not(unix))]
pub(crate) fn log_ancestor(_: HarnessId, _: &str, _: u64) -> Option<Orchestrator> {
    None
}

/// Use the existing optional field, preserving any native parent session.
/// Only a keyed opaque ID crosses the persistence boundary. Clock inputs,
/// session keys and event IDs are the child's, with no T3 clock stream.
pub(crate) fn annotate(
    event: &mut TractionEvent,
    parent: Option<Orchestrator>,
    secret: &DeviceSecret,
) {
    if let Some(parent) = parent
        && event.project_id.is_some()
        && event.session_id.is_some()
        && event.parent_orchestrator_id.is_none()
    {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.bytes()).expect("valid HMAC key");
        mac.update(b"traction/v1/t3-parent\0");
        mac.update(&parent.pid.to_le_bytes());
        mac.update(&parent.born.to_le_bytes());
        let mut id = String::from("t3:");
        for byte in mac.finalize().into_bytes() {
            write!(&mut id, "{byte:02x}").expect("writing to a String cannot fail");
        }
        event.parent_orchestrator_id = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    fn process(pid: u32, parent: u32, born: u64, name: &str) -> Process {
        Process {
            pid,
            parent,
            born,
            name: name.into(),
        }
    }

    #[test]
    fn supported_children_follow_t3_through_launchers_across_os_process_shapes() {
        for (harness, child, helper, root) in [
            (HarnessId::ClaudeCode, "claude", "sh", "t3"),
            (HarnessId::CodexCli, "codex", "t3-spawn", "t3"),
            (HarnessId::OpenCode, "opencode.exe", "cmd.exe", "t3.exe"),
        ] {
            let child = process(47, 36, 300, child);
            let table = HashMap::from([
                (47, child.clone()),
                (36, process(36, 25, 200, helper)),
                (25, process(25, 1, 100, root)),
            ]);
            let read = |pid| table.get(&pid).cloned();
            assert_eq!(
                ancestor(child.clone(), harness, read),
                Some(Orchestrator { pid: 25, born: 100 })
            );
            assert_eq!(
                ancestor(process(48, 1, 301, &child.name), harness, read),
                None
            );
            assert_eq!(
                ancestor(child.clone(), harness, |pid| (pid != 36)
                    .then(|| read(pid))
                    .flatten()),
                None
            );
            assert_eq!(
                ancestor(child.clone(), harness, |pid| {
                    if pid == 36 {
                        Some(process(pid, 25, 350, helper))
                    } else {
                        read(pid)
                    }
                }),
                None,
                "replacement parent was born after the child"
            );
            let reads = Cell::new(0);
            assert_eq!(
                ancestor(child, harness, |pid| {
                    if pid == 36 && reads.replace(reads.get() + 1) != 0 {
                        return Some(process(36, 25, 400, helper));
                    }
                    read(pid)
                }),
                None,
                "identity changed while reading the chain"
            );
        }
    }

    #[test]
    fn provenance_keeps_native_session_identity_and_work_buckets() {
        use crate::claude_code::transcript::{self, Line, ToolNames};
        use crate::codex::rollout::{self, RolloutState};
        use crate::opencode::plugin::{self, PluginAction};
        use crate::symbol_index::SymbolIndexes;
        use crate::tail::LineAt;
        use traction_core::{EventType, RollupInput, TRACTION_RULES_2, work_buckets};

        let temp = tempfile::tempdir().unwrap();
        let secret = DeviceSecret::load_or_create(temp.path()).unwrap();
        let project = format!("git:{}", "a".repeat(64));
        let parent = Orchestrator { pid: 25, born: 100 };
        let symbols = SymbolIndexes::default();
        let cwd = serde_json::to_string(temp.path().to_str().unwrap()).unwrap();
        let with_cwd = |line: &str| line.replace("\"<REPO>\"", &cwd);
        let mut tools = ToolNames::default();
        let mut claude = Vec::new();
        for line in
            include_str!("../tests/data/claude-code/api-error-stop/transcript.jsonl").lines()
        {
            if let Some(Line::Events(mapped)) =
                transcript::map_line(with_cwd(line).as_bytes(), &mut tools, &symbols).unwrap()
            {
                if claude.is_empty() {
                    claude.push(transcript::session_start(
                        &mapped.events[0],
                        &mapped.record_uuid,
                    ));
                }
                claude.extend(mapped.events);
            }
        }
        let mut codex = Vec::new();
        let mut rollout_state = RolloutState::default();
        let mut offset = 0;
        for line in include_str!(concat!(
            "../tests/data/codex/t3-linked-worktree/rollouts/",
            "rollout-2026-12-16T03-32-14-01a27ce8-64bb-7000-8000-000000000025.jsonl"
        ))
        .lines()
        {
            rollout::map_line(
                &mut rollout_state,
                with_cwd(line).as_bytes(),
                LineAt {
                    identity: "1:2",
                    offset,
                },
                &symbols,
                &mut codex,
            )
            .unwrap();
            offset += line.len() as u64 + 1;
        }
        let opencode = include_str!("../tests/data/opencode/v2/two-turns/posts.jsonl")
            .lines()
            .take(3)
            .map(
                |line| match plugin::map_post(with_cwd(line).as_bytes(), 60_000, &symbols) {
                    PluginAction::Event(event, None) => *event,
                    action => panic!("expected a captured plugin event, got {action:?}"),
                },
            )
            .collect::<Vec<_>>();
        for mut original in [claude, codex, opencode] {
            original.retain(|event| {
                matches!(
                    event.event_type,
                    EventType::SessionStart
                        | EventType::PromptSubmit
                        | EventType::TurnEnd
                        | EventType::StopFailure
                )
            });
            assert_eq!(original.len(), 3);
            for (event, ms) in original.iter_mut().zip([60_000, 62_000, 78_000]) {
                event.timestamp_ms = ms;
                event.project_id = Some(project.clone());
            }
            let mut attributed = original.clone();
            for (child, original) in attributed.iter_mut().zip(&original) {
                annotate(child, Some(parent), &secret);
                // Additional observations of the same parent only decorate the
                // same child event, and cannot create an independent event.
                let once = child.clone();
                annotate(child, Some(parent), &secret);
                assert_eq!(*child, once);
                assert_eq!(child.session_id, original.session_id);
                assert_eq!(child.event_id, original.event_id);
                child.validate().unwrap();
            }
            let id = attributed[0].parent_orchestrator_id.as_ref().unwrap();
            assert!(id.starts_with("t3:"));
            assert_eq!(attributed[1].parent_orchestrator_id.as_ref(), Some(id));
            let buckets = |events| {
                work_buckets(
                    &TRACTION_RULES_2,
                    &RollupInput {
                        events,
                        presence: &[],
                        commits: &[],
                        baseline: &[],
                        from_ms: 60_000,
                        to_ms: 120_000,
                    },
                )
            };
            assert_eq!(buckets(&attributed), buckets(&original));
            let counted = buckets(&attributed);
            assert_eq!(counted.len(), 1);
            assert_eq!(counted[0].agent_compute_sec, 16);

            let mut reused_pid = original[0].clone();
            annotate(
                &mut reused_pid,
                Some(Orchestrator {
                    born: 500,
                    ..parent
                }),
                &secret,
            );
            assert_ne!(reused_pid.parent_orchestrator_id.as_ref(), Some(id));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn native_process_and_file_identity_readers_distinguish_read_only_and_writable_fds() {
        use std::os::unix::fs::MetadataExt;
        let pid = std::process::id();
        let proc = platform::Processes::new().unwrap();
        let own = proc.read(pid).unwrap();
        assert_eq!(own.pid, pid);
        // SAFETY: getppid accepts no pointers.
        assert_eq!(own.parent, unsafe { libc::getppid() } as u32);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-synthetic.jsonl");
        std::fs::write(&path, b"fixture").unwrap();
        let reader = std::fs::File::open(&path).unwrap();
        let meta = reader.metadata().unwrap();
        let file = (meta.dev(), meta.ino());
        assert!(!platform::writes_file(pid, file));
        let writer = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        assert!(platform::writes_file(pid, file));
        drop(writer);
        assert!(!platform::writes_file(pid, file));
    }
}
