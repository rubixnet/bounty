//! Codex rollout records, mapped to content-free Traction Events.
//!
//! One line of `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` maps to
//! zero or more events, all `attribution_source: harness_log`. A line is
//! parsed into an allowlisted struct: prompt text is reduced to
//! [`TextMetrics`] and tool output to at most one exit code inside the
//! deserializer, and every other field (tool input, model output, images,
//! instructions) is skipped by the parser, so no raw text outlives parsing.
//!
//! Mapping (`docs/protocol.md`, "Codex rollout mapping"; pinned by the real
//! `codex exec` fixtures in `tests/data/codex/`):
//! - `session_meta` → a synthesized `SESSION_START` (`cwd`, and `model_id`
//!   from the first `turn_context.model`), sent just before the session's
//!   first other event. `harness_id` from `originator`, `network_class`
//!   from `model_provider`. A subagent rollout (`source.subagent`, including
//!   `guardian`) maps to nothing at all;
//! - `turn_context` whose `cwd` differs from the session's current one →
//!   `CWD_CHANGE`;
//! - `event_msg` `task_started` → `PROMPT_SUBMIT`, held until the turn's
//!   first non-injected user `message` (metrics filled) or flushed with null
//!   metrics at the first record that cannot be a prompt, a turn end or a
//!   new `task_started`;
//! - `response_item` `function_call` / `custom_tool_call` → `TOOL_PRE`, and
//!   its `*_output` (same `call_id`) → `TOOL_POST`, or `TOOL_FAIL` for a
//!   non-zero exit code in a pinned output shape ([`ExitScan`]);
//! - `task_complete` / `turn_aborted` with a non-null `error` →
//!   `STOP_FAILURE`; else `TURN_END` `completed` / `aborted`;
//! - everything else (`item_completed`, `token_count`, `user_message`,
//!   `agent_message`, `reasoning`, `compacted`, `world_state`, an output
//!   with no matching call, unknown types) → nothing.
//!
//! `event_id`s are derived from the records' own IDs (thread, turn, call),
//! so a reread, a restart or a `thread/revert` file replaying history maps
//! to the same IDs and the events table's `INSERT OR IGNORE` absorbs them.

use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use traction_core::{
    AttributionSource, EndReason, EventType, HarnessId, MetricsOnly, NetworkClass, SCHEMA_VERSION,
    TractionEvent,
};

use crate::claude_code::hook::capped_identifier;
use crate::claude_code::transcript::parse_timestamp_ms;
use crate::content_metrics::{self, TextMetrics};
use crate::event_id::derived_event_id;
use crate::log;
use crate::symbol_index::SymbolIndexes;
use crate::tail::LineAt;

/// Open tool calls remembered per rollout (for their outputs' `tool_name`)
/// before the table is cleared: bounded memory.
const MAX_OPEN_CALLS: usize = 1024;

/// `originator` values that are Codex Desktop.
const DESKTOP_ORIGINATORS: [&str; 3] = ["Codex Desktop", "codex_desktop", "codex_work_desktop"];

/// Other known Codex originators, including the T3 Code app-server client.
/// The originator selects the Harness. Process evidence decides ancestry.
const CLI_ORIGINATORS: [&str; 10] = [
    "codex_cli_rs",
    "codex-tui",
    "codex-cli",
    "codex_exec",
    "codex_vscode",
    "codex_sdk_ts",
    "codex_sdk_py",
    "codex_app_server",
    "codex_mcp_server",
    "T3 Code",
];

/// Built-in local model providers (`model_provider`).
pub(crate) const LOCAL_PROVIDERS: [&str; 3] = ["ollama", "lmstudio", "ollama-chat"];

/// User-message text Codex injects (wrapped in a tag) rather than the user
/// typed, besides the AGENTS.md block below.
const AGENTS_MD_PREFIX: &str = "# AGENTS.md instructions";

/// Why a rollout line was skipped (a fixed log line, by reason code).
pub type Skip = &'static str;

const INVALID_JSON: Skip = "skipped a malformed Codex rollout line (reason: invalid_json)";
const UNEXPECTED_SHAPE: Skip = "skipped a malformed Codex rollout line (reason: unexpected_shape)";
const BAD_TIMESTAMP: Skip = "skipped a malformed Codex rollout line (reason: bad_timestamp)";
const UNKNOWN_ORIGINATOR: Skip =
    "a Codex rollout has an unknown originator; tracked as codex-cli (reason: unknown_originator)";

/// One rollout's session, from its `session_meta`.
#[derive(Debug, Clone)]
struct Session {
    thread_id: String,
    harness: HarnessId,
    network: NetworkClass,
    /// A subagent rollout: maps to nothing.
    skipped: bool,
    /// `session_meta.cwd`.
    start_cwd: Option<String>,
}

/// A `task_started` waiting for its prompt.
#[derive(Debug, Clone)]
struct Held {
    turn_id: Option<String>,
    timestamp_ms: u64,
    identity: String,
    offset: u64,
}

/// One rollout file's mapper state.
#[derive(Debug, Default)]
pub struct RolloutState {
    session: Option<Session>,
    /// `SESSION_START` still to send: `Some(timestamp)` read in the stream,
    /// `Some(None)` learned from the first line (stamped with the first
    /// event sent).
    pending_start: Option<Option<u64>>,
    /// The session's current `cwd`; unknown (`None`) after learning the
    /// session mid-file, until the next `turn_context` (the Router then
    /// falls back to the session's last stored `cwd`).
    cwd: Option<String>,
    model: Option<String>,
    held: Option<Held>,
    /// Open tool calls: `call_id` → `tool_name`.
    calls: HashMap<String, Option<String>>,
    namespace: Option<String>,
    not_before_ms: Option<u64>,
}

impl RolloutState {
    pub(super) fn configure(&mut self, namespace: Option<&str>, not_before_ms: Option<u64>) {
        if self.namespace.is_none() {
            self.namespace = namespace.map(str::to_owned);
            self.not_before_ms = not_before_ms;
        }
    }

    /// Whether the file needs its first line (its `session_meta`).
    pub fn needs_session(&self) -> bool {
        self.session.is_none()
    }

    /// Whether a line is held: a `task_started` waiting for its prompt, or
    /// a tool call waiting for its output (a restart rereads from it).
    pub fn holding(&self) -> bool {
        self.held.is_some() || !self.calls.is_empty()
    }

    /// Learns the session from the file's first line (first sight
    /// mid-file), without mapping anything.
    pub fn learn(&mut self, line: &[u8]) {
        let Ok(record) = serde_json::from_slice::<Record>(line) else {
            return;
        };
        if record.kind.as_deref() != Some("session_meta") {
            return;
        }
        if let Some(payload) = record.payload.0 {
            self.start_session(&payload, None);
        }
    }

    fn start_session(&mut self, payload: &Payload, at: Option<u64>) {
        let Some(raw_thread) = payload.id.as_deref() else {
            return;
        };
        let thread_id = self.namespace.as_ref().map_or_else(
            || raw_thread.to_owned(),
            |namespace| {
                derived_event_id(&[b"codex-thread", namespace.as_bytes(), raw_thread.as_bytes()])
            },
        );
        let originator = payload.originator.as_deref().unwrap_or_default();
        let harness = if DESKTOP_ORIGINATORS.contains(&originator) {
            HarnessId::CodexDesktop
        } else {
            if !CLI_ORIGINATORS.contains(&originator) {
                log::warn(UNKNOWN_ORIGINATOR);
            }
            HarnessId::CodexCli
        };
        let local = payload
            .model_provider
            .as_deref()
            .is_some_and(|provider| LOCAL_PROVIDERS.contains(&provider));
        self.session = Some(Session {
            thread_id,
            harness,
            network: if local {
                NetworkClass::LocalModel
            } else {
                NetworkClass::CloudApi
            },
            skipped: payload.source.subagent,
            start_cwd: payload.cwd.clone(),
        });
        self.cwd = at.and(payload.cwd.clone());
        self.pending_start = Some(at);
    }
}

/// Maps one rollout line (without its `\n`), pushing the events it yields.
pub fn map_line(
    state: &mut RolloutState,
    line: &[u8],
    at: LineAt<'_>,
    symbols: &SymbolIndexes,
    out: &mut Vec<TractionEvent>,
) -> Result<(), Skip> {
    let record: Record = serde_json::from_slice(line).map_err(|error| {
        if error.is_data() {
            UNEXPECTED_SHAPE
        } else {
            INVALID_JSON
        }
    })?;
    let Some(payload) = record.payload.0 else {
        return Ok(());
    };
    let kind = record.kind.as_deref().unwrap_or_default();
    let payload_kind = payload.kind.as_deref().unwrap_or_default();
    if kind == "session_meta" {
        if state.session.is_none() {
            let ts = timestamp(record.timestamp.as_deref())?;
            state.start_session(
                &payload,
                Some(ts).filter(|t| state.not_before_ms.is_none_or(|floor| *t >= floor)),
            );
        }
        return Ok(());
    }
    if state.not_before_ms.is_some_and(|floor| {
        record
            .timestamp
            .as_deref()
            .and_then(parse_timestamp_ms)
            .is_some_and(|ts| ts < floor)
    }) {
        return Ok(());
    }
    let Some(session) = state.session.clone() else {
        return Ok(());
    };
    if session.skipped {
        return Ok(());
    }
    let mut mapper = Mapper {
        state,
        session: &session,
        at,
        out,
    };
    match (kind, payload_kind) {
        ("turn_context", _) => {
            let ts = timestamp(record.timestamp.as_deref())?;
            if mapper.state.model.is_none() {
                mapper.state.model = payload.model.clone();
            }
            if let Some(cwd) = payload.cwd.clone() {
                // Unknown after learning the session mid-file: adopted
                // silently (a restart must not report a change again).
                let changed = mapper
                    .state
                    .cwd
                    .as_deref()
                    .is_some_and(|current| current != cwd);
                mapper.state.cwd = Some(cwd.clone());
                if changed {
                    let parts = [payload.turn_id.as_deref().unwrap_or_default(), &cwd];
                    mapper.emit(
                        EventType::CwdChange,
                        ts,
                        &parts,
                        MetricsOnly::default(),
                        None,
                    );
                }
            }
        }
        ("event_msg", "task_started") => {
            let ts = timestamp(record.timestamp.as_deref())?;
            mapper.flush_held();
            mapper.state.held = Some(Held {
                turn_id: payload.turn_id.clone(),
                timestamp_ms: ts,
                identity: at.identity.to_owned(),
                offset: at.offset,
            });
        }
        ("event_msg", "task_complete" | "turn_aborted") => {
            let ts = timestamp(record.timestamp.as_deref())?;
            mapper.flush_held();
            mapper.state.calls.clear();
            let turn = payload.turn_id.as_deref().unwrap_or_default();
            let (event_type, end) = if payload.error.is_some() {
                (EventType::StopFailure, None)
            } else if payload_kind == "task_complete" {
                (EventType::TurnEnd, Some(EndReason::Completed))
            } else {
                (EventType::TurnEnd, Some(EndReason::Aborted))
            };
            mapper.emit(event_type, ts, &[turn], MetricsOnly::default(), end);
        }
        ("event_msg", "agent_message") => mapper.flush_held(),
        ("response_item", "message") => match payload.role.as_deref() {
            Some("user") => {
                if let Some(texts) = payload.content.as_ref().and_then(Content::typed)
                    && let Some(held) = mapper.state.held.take()
                {
                    let metrics = prompt_metrics(&texts, mapper.cwd(), symbols);
                    mapper.emit_held(held, metrics);
                }
            }
            Some("assistant") => mapper.flush_held(),
            _ => {}
        },
        ("response_item", "reasoning" | "agent_message") => mapper.flush_held(),
        ("response_item", "function_call" | "custom_tool_call") => {
            let ts = timestamp(record.timestamp.as_deref())?;
            mapper.flush_held();
            let name = tool_name(payload.namespace.as_deref(), payload.name.as_deref());
            let Some(call_id) = payload.call_id.clone() else {
                return Ok(());
            };
            if mapper.state.calls.len() >= MAX_OPEN_CALLS {
                mapper.state.calls.clear();
            }
            mapper.state.calls.insert(call_id.clone(), name.clone());
            let metrics = MetricsOnly {
                tool_name: name,
                ..MetricsOnly::default()
            };
            mapper.emit(
                EventType::ToolPre,
                ts,
                &[call_id.as_str(), "pre"],
                metrics,
                None,
            );
        }
        ("response_item", "function_call_output" | "custom_tool_call_output") => {
            let Some(call_id) = payload.call_id.clone() else {
                return Ok(());
            };
            if !mapper.state.calls.contains_key(&call_id) {
                return Ok(());
            }
            // A bad timestamp skips the line but keeps the call open.
            let ts = timestamp(record.timestamp.as_deref())?;
            let name = mapper.state.calls.remove(&call_id).flatten();
            let exit_code = payload
                .output
                .as_ref()
                .and_then(|scan| scan.exit_code(name.as_deref()));
            let event_type = if exit_code.is_some_and(|code| code != 0) {
                EventType::ToolFail
            } else {
                EventType::ToolPost
            };
            let metrics = MetricsOnly {
                tool_name: name,
                exit_code,
                ..MetricsOnly::default()
            };
            mapper.emit(event_type, ts, &[call_id.as_str(), "post"], metrics, None);
        }
        _ => {}
    }
    Ok(())
}

struct Mapper<'a> {
    state: &'a mut RolloutState,
    session: &'a Session,
    at: LineAt<'a>,
    out: &'a mut Vec<TractionEvent>,
}

impl Mapper<'_> {
    fn cwd(&self) -> Option<&str> {
        self.state.cwd.as_deref()
    }

    /// Flushes a held `task_started` with null metrics.
    fn flush_held(&mut self) {
        if let Some(held) = self.state.held.take() {
            self.emit_held(held, MetricsOnly::default());
        }
    }

    fn emit_held(&mut self, held: Held, metrics: MetricsOnly) {
        let at = LineAt {
            identity: &held.identity,
            offset: held.offset,
        };
        let parts = [held.turn_id.as_deref().unwrap_or_default()];
        self.emit_at(
            at,
            EventType::PromptSubmit,
            held.timestamp_ms,
            &parts,
            metrics,
            None,
        );
    }

    fn emit(
        &mut self,
        event_type: EventType,
        timestamp_ms: u64,
        parts: &[&str],
        metrics: MetricsOnly,
        end: Option<EndReason>,
    ) {
        self.emit_at(self.at, event_type, timestamp_ms, parts, metrics, end);
    }

    /// Pushes one event (after the session's pending `SESSION_START`).
    /// `parts` are the record IDs it is derived from; an empty first part
    /// (a record without its own ID) falls back to the line's place.
    fn emit_at(
        &mut self,
        at: LineAt<'_>,
        event_type: EventType,
        timestamp_ms: u64,
        parts: &[&str],
        metrics: MetricsOnly,
        end_reason: Option<EndReason>,
    ) {
        if let Some(start) = self.state.pending_start.take() {
            let model_id = self.state.model.clone().and_then(capped_identifier);
            let mut event = self.event(
                EventType::SessionStart,
                start.unwrap_or(timestamp_ms),
                &["session_start"],
                MetricsOnly::default(),
            );
            event.cwd = self.session.start_cwd.clone();
            event.model_id = model_id;
            if event.validate().is_ok() {
                self.out.push(event);
            }
        }
        let offset = at.offset.to_string();
        let timestamp = timestamp_ms.to_string();
        let fallback = [
            if self.state.namespace.is_some() {
                &timestamp
            } else {
                at.identity
            },
            &offset,
        ];
        let parts = if parts.first().is_none_or(|first| first.is_empty()) {
            &fallback[..]
        } else {
            parts
        };
        let mut event = self.event(event_type, timestamp_ms, parts, metrics);
        event.end_reason = end_reason;
        if event.validate().is_ok() {
            self.out.push(event);
        }
    }

    fn event(
        &self,
        event_type: EventType,
        timestamp_ms: u64,
        parts: &[&str],
        metrics_only: MetricsOnly,
    ) -> TractionEvent {
        let harness = self.session.harness;
        let mut id_parts: Vec<&[u8]> = vec![
            harness.as_str().as_bytes(),
            self.session.thread_id.as_bytes(),
        ];
        id_parts.extend(parts.iter().map(|part| part.as_bytes()));
        id_parts.push(event_type.as_str().as_bytes());
        TractionEvent {
            schema_version: SCHEMA_VERSION,
            event_id: derived_event_id(&id_parts),
            timestamp_ms,
            harness_id: Some(harness),
            session_id: Some(self.session.thread_id.clone()),
            parent_orchestrator_id: None,
            event_type,
            end_reason: None,
            cwd: self.state.cwd.clone(),
            project_id: None,
            model_id: None,
            network_class: self.session.network,
            attribution_source: AttributionSource::HarnessLog,
            metrics_only,
        }
    }
}

fn timestamp(stamp: Option<&str>) -> Result<u64, Skip> {
    stamp.and_then(parse_timestamp_ms).ok_or(BAD_TIMESTAMP)
}

/// `namespace` and `name` joined with `.`, as a safe identifier capped to
/// the identifier length; `None` when it is not one.
fn tool_name(namespace: Option<&str>, name: Option<&str>) -> Option<String> {
    let name = name.filter(|name| !name.is_empty())?;
    let joined = match namespace.filter(|ns| !ns.is_empty()) {
        Some(namespace) => format!("{namespace}.{name}"),
        None => name.to_owned(),
    };
    capped_identifier(joined)
}

/// `PROMPT_SUBMIT` metrics of a prompt made of `texts`. `repo_symbol_hits`
/// counts their distinct words found in the file-name index of the Project
/// holding `cwd`; the words are dropped here.
fn prompt_metrics(
    texts: &[TextMetrics],
    cwd: Option<&str>,
    symbols: &SymbolIndexes,
) -> MetricsOnly {
    let hits = cwd.and_then(|cwd| {
        let mut total = 0u64;
        let mut known = false;
        for metrics in texts {
            if let Some(n) = symbols.hits_at(Some(cwd), &metrics.candidates) {
                known = true;
                total = total.saturating_add(n);
            }
        }
        known.then_some(total)
    });
    MetricsOnly {
        prompt_char_len: Some(
            texts
                .iter()
                .map(|metrics| metrics.prompt_char_len)
                .fold(0, u64::saturating_add),
        ),
        repo_symbol_hits: hits,
        has_stacktrace: Some(texts.iter().any(|metrics| metrics.has_stacktrace)),
        ..MetricsOnly::default()
    }
}

// ------------------------------------------------------------------ parsing

/// The only record fields the mapping reads. Everything else is skipped.
#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type", default, deserialize_with = "string")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "string")]
    timestamp: Option<String>,
    #[serde(default)]
    payload: Lenient<Payload>,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type", default, deserialize_with = "string")]
    kind: Option<String>,
    /// `session_meta`: the thread ID.
    #[serde(default, deserialize_with = "string")]
    id: Option<String>,
    #[serde(default, deserialize_with = "string")]
    originator: Option<String>,
    #[serde(default, deserialize_with = "string")]
    model_provider: Option<String>,
    #[serde(default)]
    source: SourceKind,
    /// `session_meta`, `turn_context`.
    #[serde(default, deserialize_with = "string")]
    cwd: Option<String>,
    /// `turn_context`.
    #[serde(default, deserialize_with = "string")]
    model: Option<String>,
    #[serde(default, deserialize_with = "string")]
    turn_id: Option<String>,
    /// `task_complete` / `turn_aborted`: present and not null on failure.
    #[serde(default)]
    error: Option<IgnoredAny>,
    /// `message`.
    #[serde(default, deserialize_with = "string")]
    role: Option<String>,
    #[serde(default)]
    content: Option<Content>,
    /// Tool calls.
    #[serde(default, deserialize_with = "string")]
    name: Option<String>,
    #[serde(default, deserialize_with = "string")]
    namespace: Option<String>,
    #[serde(default, deserialize_with = "string")]
    call_id: Option<String>,
    /// Tool outputs: scanned for an exit code, then dropped.
    #[serde(default)]
    output: Option<ExitScan>,
}

/// `session_meta.source`: only whether it is a `subagent` object.
#[derive(Default)]
struct SourceKind {
    subagent: bool,
}

impl<'de> Deserialize<'de> for SourceKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SourceVisitor;
        impl<'de> Visitor<'de> for SourceVisitor {
            type Value = SourceKind;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a session source")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SourceKind, A::Error> {
                let mut subagent = false;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    subagent |= key == "subagent";
                    map.next_value::<IgnoredAny>()?;
                }
                Ok(SourceKind { subagent })
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<SourceKind, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(SourceKind::default())
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<SourceKind, E> {
                Ok(SourceKind::default())
            }
            fn visit_unit<E: de::Error>(self) -> Result<SourceKind, E> {
                Ok(SourceKind::default())
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<SourceKind, E> {
                Ok(SourceKind::default())
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<SourceKind, E> {
                Ok(SourceKind::default())
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<SourceKind, E> {
                Ok(SourceKind::default())
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<SourceKind, E> {
                Ok(SourceKind::default())
            }
        }
        deserializer.deserialize_any(SourceVisitor)
    }
}

/// A message's `content`, each text item measured while parsing.
struct Content {
    items: Vec<Item>,
}

enum Item {
    /// Text Codex injected (a wrapped context block).
    Injected,
    /// Text the user may have typed, measured and dropped.
    Text(TextMetrics),
    Image,
    Other,
}

impl Content {
    /// The metrics of the typed texts of a user message, or `None` when it
    /// is not a prompt (only injected context). An image with no text is a
    /// prompt of length 0.
    fn typed(&self) -> Option<Vec<TextMetrics>> {
        let texts: Vec<TextMetrics> = self
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text(metrics) => Some(metrics.clone()),
                _ => None,
            })
            .collect();
        let has_image = self.items.iter().any(|item| matches!(item, Item::Image));
        let has_injected = self.items.iter().any(|item| matches!(item, Item::Injected));
        if !texts.is_empty() || (has_image && !has_injected) {
            Some(texts)
        } else {
            None
        }
    }
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContentVisitor;
        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = Content;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("message content")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Content, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<Lenient<RawItem>>()? {
                    items.push(item.0.map_or(Item::Other, RawItem::into_item));
                }
                Ok(Content { items })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Content, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Content { items: Vec::new() })
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Content, E> {
                Ok(Content { items: Vec::new() })
            }
            fn visit_unit<E: de::Error>(self) -> Result<Content, E> {
                Ok(Content { items: Vec::new() })
            }
        }
        deserializer.deserialize_any(ContentVisitor)
    }
}

#[derive(Deserialize)]
struct RawItem {
    #[serde(rename = "type", default, deserialize_with = "string")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "measured")]
    text: Option<Measured>,
}

/// One text item reduced while parsing.
enum Measured {
    Injected,
    Text(TextMetrics),
}

impl RawItem {
    fn into_item(self) -> Item {
        match (self.kind.as_deref(), self.text) {
            (Some("input_text"), Some(Measured::Injected)) => Item::Injected,
            (Some("input_text"), Some(Measured::Text(metrics))) => Item::Text(metrics),
            (Some("input_image"), _) => Item::Image,
            _ => Item::Other,
        }
    }
}

fn measured<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Measured>, D::Error> {
    Ok(string(deserializer)?.map(|text| {
        if is_injected(&text) {
            Measured::Injected
        } else {
            Measured::Text(content_metrics::measure(&text))
        }
    }))
}

/// Whether `text` is context Codex injects as a user message: a block
/// wrapped in one tag (`<environment_context>…</environment_context>`,
/// `<user_instructions>`, `<turn_aborted>`, …) or the AGENTS.md block.
pub fn is_injected(text: &str) -> bool {
    let text = text.trim();
    if text.starts_with(AGENTS_MD_PREFIX) {
        return true;
    }
    let Some(rest) = text.strip_prefix('<') else {
        return false;
    };
    let Some(end) = rest.find('>') else {
        return false;
    };
    let tag = &rest[..end];
    !tag.is_empty()
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && text.ends_with(&format!("</{tag}>"))
}

/// What a tool output is reduced to: the exit codes of its pinned shapes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExitScan {
    /// `exec_command` text: a `Process exited with code N` / `Exit code: N`
    /// line in the header before `Output:`, or the last line when there is
    /// no `Output:` header.
    text: Option<i64>,
    /// Code-mode `exec`: text items that are a stringified `exec_command`
    /// result (`{"chunk_id": …, "exit_code": N, …}`); the first non-zero,
    /// else the first.
    results: Option<i64>,
}

impl ExitScan {
    /// The exit code of an output of `tool`, from its pinned shape only.
    fn exit_code(&self, tool: Option<&str>) -> Option<i64> {
        match tool? {
            "exec_command" => self.text,
            "exec" => self.results,
            _ => None,
        }
    }

    fn of_text(&mut self, text: &str) {
        if self.text.is_none() {
            self.text = exit_line(text);
        }
    }

    fn of_item(&mut self, text: &str) {
        let Some(code) = result_exit_code(text) else {
            return;
        };
        if self.results.is_none_or(|seen| seen == 0) {
            self.results = Some(code);
        }
    }
}

/// The exit code of an `exec_command` text output: a header line before
/// `Output:`, or the last line of an output with no `Output:` header.
fn exit_line(text: &str) -> Option<i64> {
    let parse = |line: &str| {
        let line = line.trim();
        line.strip_prefix("Process exited with code ")
            .or_else(|| line.strip_prefix("Exit code: "))
            .and_then(|code| code.parse::<i64>().ok())
    };
    for line in text.lines() {
        if line.trim() == "Output:" {
            // A header without the line: the command's own output (which
            // may end with such a line) never counts.
            return None;
        }
        if let Some(code) = parse(line) {
            return Some(code);
        }
    }
    // No header: the last line.
    text.lines().next_back().and_then(parse)
}

/// The `exit_code` of a stringified `exec_command` result object.
fn result_exit_code(text: &str) -> Option<i64> {
    let text = text.trim();
    if !text.starts_with('{') || !text.contains("\"exit_code\"") || !text.contains("\"chunk_id\"") {
        return None;
    }
    #[derive(Deserialize)]
    struct Result {
        chunk_id: Option<IgnoredAny>,
        exit_code: Option<i64>,
    }
    let result: Result = serde_json::from_str(text).ok()?;
    result.chunk_id.and(result.exit_code)
}

impl<'de> Deserialize<'de> for ExitScan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ScanVisitor;
        impl<'de> Visitor<'de> for ScanVisitor {
            type Value = ExitScan;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a tool output")
            }
            fn visit_str<E: de::Error>(self, text: &str) -> Result<ExitScan, E> {
                let mut scan = ExitScan::default();
                scan.of_text(text);
                Ok(scan)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ExitScan, A::Error> {
                let mut scan = ExitScan::default();
                while let Some(item) = seq.next_element::<Lenient<OutputItem>>()? {
                    if let Some(text) = item.0.and_then(|item| item.text) {
                        scan.of_item(&text);
                    }
                }
                Ok(scan)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ExitScan, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(ExitScan::default())
            }
            fn visit_unit<E: de::Error>(self) -> Result<ExitScan, E> {
                Ok(ExitScan::default())
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<ExitScan, E> {
                Ok(ExitScan::default())
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<ExitScan, E> {
                Ok(ExitScan::default())
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<ExitScan, E> {
                Ok(ExitScan::default())
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<ExitScan, E> {
                Ok(ExitScan::default())
            }
        }
        deserializer.deserialize_any(ScanVisitor)
    }
}

#[derive(Deserialize)]
struct OutputItem {
    #[serde(default, deserialize_with = "string")]
    text: Option<String>,
}

/// `Some` for a JSON string, `None` for anything else (never an error), so
/// record types the mapping ignores never fail on their own shapes.
fn string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    struct StringVisitor;
    impl<'de> Visitor<'de> for StringVisitor {
        type Value = Option<String>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_str<E: de::Error>(self, text: &str) -> Result<Option<String>, E> {
            Ok(Some(text.to_owned()))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Option<String>, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Option<String>, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Option<String>, E> {
            Ok(None)
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Option<String>, E> {
            Ok(None)
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Option<String>, E> {
            Ok(None)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Option<String>, E> {
            Ok(None)
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Option<String>, E> {
            Ok(None)
        }
    }
    deserializer.deserialize_any(StringVisitor)
}

/// `T` when the value is a JSON object, else skipped (`None`).
struct Lenient<T>(Option<T>);

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LenientVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for LenientVisitor<T> {
            type Value = Lenient<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Lenient<T>, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(|value| Lenient(Some(value)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Lenient<T>, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Lenient(None))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Lenient<T>, E> {
                Ok(Lenient(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Lenient<T>, E> {
                Ok(Lenient(None))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Lenient<T>, E> {
                Ok(Lenient(None))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Lenient<T>, E> {
                Ok(Lenient(None))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Lenient<T>, E> {
                Ok(Lenient(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Lenient<T>, E> {
                Ok(Lenient(None))
            }
        }
        deserializer.deserialize_any(LenientVisitor(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_context_and_agents_md_blocks_are_injected_but_typed_text_is_not() {
        for injected in [
            "<environment_context>\n  <cwd>/code/app</cwd>\n</environment_context>",
            "  <user_instructions>be terse</user_instructions>\n",
            "<turn_aborted>\nThe user interrupted the previous turn.\n</turn_aborted>",
            "# AGENTS.md instructions for /code/app\n\n<INSTRUCTIONS>\nx\n</INSTRUCTIONS>",
        ] {
            assert!(is_injected(injected), "{injected:?}");
        }
        for typed in [
            "fix the build",
            "<b>bold</b> is wrapped but this is not",
            "<environment_context> what does this tag do?",
            "why does <div> render twice? </div>",
            "",
        ] {
            assert!(!is_injected(typed), "{typed:?}");
        }
    }

    #[test]
    fn exit_codes_come_only_from_the_pinned_lines() {
        let header =
            "Chunk ID: 0f\nWall time: 0.0 seconds\nProcess exited with code 2\nOutput:\nok\n";
        assert_eq!(exit_line(header), Some(2));
        assert_eq!(exit_line("some output\nExit code: 1"), Some(1));
        // A matching line inside the command's own output is not the header.
        assert_eq!(exit_line("Output:\nProcess exited with code 3\nmore"), None);
        // With a header, the command's own last line never counts.
        assert_eq!(exit_line("Chunk ID: 0f\nOutput:\nExit code: 1"), None);
        assert_eq!(exit_line("Script completed\nOutput:\n"), None);
        assert_eq!(
            result_exit_code(
                r#"{"chunk_id":"9","wall_time_seconds":0.1,"exit_code":1,"output":""}"#
            ),
            Some(1)
        );
        assert_eq!(result_exit_code(r#"{"exit_code":1}"#), None);
    }
}
