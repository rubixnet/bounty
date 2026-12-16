//! The OpenCode plugin route: the post shape and its mapping.
//!
//! The Traction plugin (`packages/opencode-plugin`, one file for OpenCode 1.x
//! and 2.x) posts a small allowlisted JSON body per OpenCode hook. It is
//! parsed into an allowlisted struct: unknown fields are skipped and never
//! kept, and the prompt is reduced to [`TextMetrics`] inside the
//! deserializer, so its text never outlives parsing. Each `kind` maps to at
//! most one Traction Event (`docs/protocol.md` section 1, "OpenCode plugin
//! route"); `pause` / `resume` map to a Session Pause instead.
//!
//! V1 prompt text: `opencode run` on 1.19.x hands the plugin the message
//! wrapped in JSON quotes (`"\"hello\""`, captured in the fixtures). A prompt
//! that parses as one JSON string is therefore measured as that string, and
//! only for `major: 1`; V2 prompts are measured as sent.

use serde::{Deserialize, Deserializer};
use traction_core::{
    AttributionSource, EndReason, EventType, HarnessId, MAX_IDENTIFIER_LEN, MetricsOnly,
    NetworkClass, SCHEMA_VERSION, TractionEvent, ValidationError,
};

use crate::claude_code::hook::capped_identifier;
use crate::claude_code::pause::PauseAction;
use crate::codex::rollout::LOCAL_PROVIDERS;
use crate::content_metrics::{self, TextMetrics};
use crate::event_id::{derived_event_id, fresh_event_id};
use crate::symbol_index::SymbolIndexes;
use crate::t3::PluginProcess;

/// The bus route the plugin posts to.
pub const PLUGIN_PATH: &str = "/v1/hooks/opencode";

/// Largest plugin post body: the same cap as the Claude Code hook route.
pub const MAX_PLUGIN_BODY_BYTES: usize = crate::claude_code::hook::MAX_HOOK_BODY_BYTES;

const HARNESS_ID_PART: &[u8] = b"opencode";

/// The deterministic id of a tool event (`TOOL_PRE`, `TOOL_POST`,
/// `TOOL_FAIL`) for `(opencode, session_id, call_id, phase)`. The plugin
/// route and the DB poller derive the same id for the same fact.
pub fn tool_event_id(session_id: &str, call_id: &str, phase: EventType) -> String {
    derived_event_id(&[
        HARNESS_ID_PART,
        session_id.as_bytes(),
        call_id.as_bytes(),
        phase.as_str().as_bytes(),
    ])
}

/// The deterministic id of a `PROMPT_SUBMIT`, from `(opencode, session_id,
/// message_id, "prompt")`.
pub fn prompt_event_id(session_id: &str, message_id: &str) -> String {
    derived_event_id(&[
        HARNESS_ID_PART,
        session_id.as_bytes(),
        message_id.as_bytes(),
        b"prompt",
    ])
}

/// Whether an OpenCode provider id is a built-in local one (D17).
pub fn is_local_provider(provider_id: &str) -> bool {
    LOCAL_PROVIDERS.contains(&provider_id)
}

/// What a plugin post asks the daemon to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginAction {
    Nothing,
    Event(Box<TractionEvent>, Option<PluginProcess>),
    Pause {
        action: PauseAction,
        session_id: String,
        at_ms: u64,
    },
}

/// A prompt, reduced to metrics while parsing.
#[derive(Debug, Clone)]
struct Prompt {
    /// Of the text as sent.
    metrics: TextMetrics,
    /// Of the text decoded from one surrounding JSON string, when it is one.
    unquoted: Option<TextMetrics>,
}

fn measured<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Prompt>, D::Error> {
    let text: Option<std::borrow::Cow<'de, str>> = Option::deserialize(deserializer)?;
    Ok(text.map(|text| Prompt {
        metrics: content_metrics::measure(&text),
        unquoted: (text.len() >= 2 && text.starts_with('"') && text.ends_with('"'))
            .then(|| serde_json::from_str::<String>(&text).ok())
            .flatten()
            .map(|decoded| content_metrics::measure(&decoded)),
    }))
}

/// An integer exit code; anything else is dropped rather than failing the post.
fn lenient_integer<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| value.as_i64()))
}

#[derive(Deserialize)]
struct Payload {
    #[serde(default, deserialize_with = "lenient_integer")]
    major: Option<i64>,
    kind: String,
    #[serde(default, deserialize_with = "lenient_integer")]
    pid: Option<i64>,
    #[serde(default, deserialize_with = "lenient_integer")]
    ts: Option<i64>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    parent_session_id: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default, deserialize_with = "lenient_integer")]
    exit_code: Option<i64>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default, deserialize_with = "measured")]
    prompt: Option<Prompt>,
}

/// What a `kind` maps to.
enum Mapping {
    Event(EventType, Option<EndReason>),
    Pause(PauseAction),
}

fn mapping(kind: &str) -> Option<Mapping> {
    Some(match kind {
        "session_start" => Mapping::Event(EventType::SessionStart, None),
        "prompt" => Mapping::Event(EventType::PromptSubmit, None),
        "tool_pre" => Mapping::Event(EventType::ToolPre, None),
        "tool_post" => Mapping::Event(EventType::ToolPost, None),
        "tool_fail" => Mapping::Event(EventType::ToolFail, None),
        "permission" => Mapping::Event(EventType::PermissionRequest, None),
        "turn_end" => Mapping::Event(EventType::TurnEnd, Some(EndReason::Completed)),
        "turn_abort" => Mapping::Event(EventType::TurnEnd, Some(EndReason::Aborted)),
        "stop_failure" => Mapping::Event(EventType::StopFailure, None),
        "session_end" => Mapping::Event(EventType::SessionEnd, None),
        "pause" => Mapping::Pause(PauseAction::Stop),
        "resume" => Mapping::Pause(PauseAction::Resume),
        _ => return None,
    })
}

/// Maps one plugin post body. An unusable body maps to
/// [`PluginAction::Nothing`].
pub fn map_post(body: &[u8], received_ms: u64, symbols: &SymbolIndexes) -> PluginAction {
    match serde_json::from_slice::<Payload>(body) {
        Ok(payload) => map_payload(payload, received_ms, symbols),
        Err(_) => PluginAction::Nothing,
    }
}

fn map_payload(payload: Payload, received_ms: u64, symbols: &SymbolIndexes) -> PluginAction {
    let Some(mapping) = mapping(&payload.kind) else {
        return PluginAction::Nothing;
    };
    let Some(session_id) = payload.session_id else {
        return PluginAction::Nothing;
    };
    let (event_type, end_reason) = match mapping {
        Mapping::Event(event_type, end_reason) => (event_type, end_reason),
        // Validated below like any event, so a pause is keyed by a safe id.
        Mapping::Pause(_) => (EventType::SessionEnd, None),
    };
    let tool_event = matches!(
        event_type,
        EventType::ToolPre | EventType::ToolPost | EventType::ToolFail
    );
    let prompt = payload
        .prompt
        .filter(|_| event_type == EventType::PromptSubmit)
        .map(|prompt| match (payload.major, prompt.unquoted) {
            (Some(1), Some(unquoted)) => unquoted,
            _ => prompt.metrics,
        });
    // A pause is keyed by the session alone: a bad `cwd` must not lose it.
    let cwd = payload
        .cwd
        .filter(|_| matches!(mapping, Mapping::Event(..)));
    let repo_symbol_hits = prompt
        .as_ref()
        .and_then(|m| symbols.hits_at(cwd.as_deref(), &m.candidates));
    let event_id = match (event_type, &payload.call_id, &payload.message_id) {
        (_, Some(call), _) if tool_event => tool_event_id(&session_id, call, event_type),
        (EventType::PromptSubmit, _, Some(message)) => prompt_event_id(&session_id, message),
        _ => fresh_event_id(received_ms),
    };
    let local = payload
        .provider_id
        .as_deref()
        .is_some_and(is_local_provider);
    let mut event = TractionEvent {
        schema_version: SCHEMA_VERSION,
        event_id,
        timestamp_ms: received_ms,
        harness_id: Some(HarnessId::OpenCode),
        session_id: Some(session_id),
        parent_orchestrator_id: payload.parent_session_id,
        event_type,
        end_reason,
        cwd,
        project_id: None,
        model_id: payload
            .model_id
            .filter(|_| event_type == EventType::PromptSubmit)
            .and_then(|model| (model.len() <= MAX_IDENTIFIER_LEN).then_some(model))
            .and_then(capped_identifier),
        network_class: if local {
            NetworkClass::LocalModel
        } else {
            NetworkClass::CloudApi
        },
        attribution_source: AttributionSource::HarnessPlugin,
        metrics_only: MetricsOnly {
            prompt_char_len: prompt.as_ref().map(|m| m.prompt_char_len),
            repo_symbol_hits,
            has_stacktrace: prompt.as_ref().map(|m| m.has_stacktrace),
            tool_name: payload
                .tool
                .filter(|_| tool_event || event_type == EventType::PermissionRequest)
                .and_then(capped_identifier),
            exit_code: payload.exit_code.filter(|_| tool_event),
            ..MetricsOnly::default()
        },
    };
    // A bad parent id costs the link, not the event.
    if event.validate() == Err(ValidationError::InvalidParentOrchestratorId) {
        event.parent_orchestrator_id = None;
    }
    if event.validate().is_err() {
        return PluginAction::Nothing;
    }
    match mapping {
        Mapping::Pause(action) => PluginAction::Pause {
            action,
            session_id: event.session_id.unwrap_or_default(),
            at_ms: received_ms,
        },
        Mapping::Event(..) => {
            let process = payload.pid.and_then(|pid| {
                Some(PluginProcess {
                    pid: pid.try_into().ok()?,
                    sent_ms: payload.ts?.try_into().ok()?,
                })
            });
            PluginAction::Event(Box::new(event), process)
        }
    }
}
