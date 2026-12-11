//! Reading `opencode.db`, read-only, into Traction Events.
//!
//! One [`read`] is one short transaction on a connection opened `mode=ro`
//! with `PRAGMA query_only = ON` and closed by the caller afterwards. It
//! decides from `sqlite_master` which table sets exist, reads each set from
//! its own cursor and maps the rows (see [`Set`] for the two sets). Nothing
//! is ever written, migrated or checkpointed.
//!
//! - **Cursors.** A set seen for the first time has its cursor initialised
//!   to `max(its largest time_updated, now)` and nothing is read from it:
//!   history is never backfilled, including the old rows a V1 to V2
//!   migration copies into V2 tables that already existed (empty) in a V1
//!   database. Afterwards rows with `time_updated >= cursor` are read and
//!   the cursor moves to the largest `time_updated` seen. Re-reading the rows
//!   at the cursor is harmless: ids are deterministic.
//! - **Content.** Only the JSON paths named below are extracted, inside
//!   SQLite (`json_extract`), so tool output and reasoning never reach the
//!   daemon. A user prompt's text is reduced to metrics in memory and
//!   dropped at once.
//! - **Mapping** (`harness_db_poll`, `timestamp_ms` = the row's own time):
//!   a session row is a synthesized `SESSION_START`; a user message a
//!   `PROMPT_SUBMIT`; a tool part `TOOL_PRE` (and, once finished, `TOOL_POST`
//!   or `TOOL_FAIL`, with the same ids the plugin route derives for the
//!   same call, so the two sources deduplicate); a finished V1 assistant
//!   message (or a V2 `idle` row) a `TURN_END`; an aborted one
//!   `TURN_END{aborted}`; a failed one `STOP_FAILURE`. Pending/streaming
//!   tool states, text and reasoning parts map to nothing.
//! - **Malformed rows** are skipped with a reason code; row content is never
//!   logged.

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, params};
use traction_core::{
    AttributionSource, EndReason, EventType, HarnessId, MetricsOnly, NetworkClass, SCHEMA_VERSION,
    TractionEvent, ValidationError,
};

use crate::claude_code::hook::capped_identifier;
use crate::content_metrics::{self, TextMetrics};
use crate::event_id::derived_event_id;
use crate::opencode::plugin::{is_local_provider, prompt_event_id, tool_event_id};
use crate::symbol_index::SymbolIndexes;

const HARNESS_ID_PART: &[u8] = b"opencode";

/// A V1 user message with no text part yet is held back this long (OpenCode
/// writes the text part just after the message row); a message that stays
/// text-less longer than this is a prompt without text (files only).
const TEXT_PART_GRACE_MS: i64 = 10_000;

/// One of the two table layouts OpenCode has used. A V1 database also holds
/// empty V2 tables, so each set is judged on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Set {
    /// `session` / `message` / `part` (role and type live in JSON `data`).
    V1,
    /// `session_v2` / `session_message` / `session_part`.
    V2,
}

impl Set {
    pub const ALL: [Set; 2] = [Set::V1, Set::V2];

    /// The key of the set's persisted cursor.
    pub fn as_str(self) -> &'static str {
        match self {
            Set::V1 => "v1",
            Set::V2 => "v2",
        }
    }

    pub fn from_key(key: &str) -> Option<Set> {
        Set::ALL.into_iter().find(|set| set.as_str() == key)
    }

    fn tables(self) -> [&'static str; 3] {
        match self {
            Set::V1 => ["session", "message", "part"],
            Set::V2 => ["session_v2", "session_message", "session_part"],
        }
    }
}

/// One event with the `time_updated` of the row it came from.
#[derive(Debug, Clone)]
pub struct Mapped {
    pub event: TractionEvent,
    pub row_ms: i64,
}

/// What one [`read`] found in one table set.
#[derive(Debug)]
pub struct SetRead {
    pub set: Set,
    /// The set's cursor after this read.
    pub cursor_ms: i64,
    /// The set's floor (see [`Plan`]).
    pub floor_ms: i64,
    /// First sight: the cursor was just initialised.
    pub first_sight: bool,
    /// Events in time order (a tool's pre before its post).
    pub events: Vec<Mapped>,
}

/// A fixed reason a row or a read was skipped.
pub type Reason = &'static str;

/// How far before a set's cursor rows are read again: a row can commit
/// after a row with a later `time_updated` was read (the timestamp is taken
/// before the commit). The poller drops what it already handed over by id.
pub const LOOKBACK_MS: i64 = 3_000;

/// Rows fetched per page of a table query.
pub const PAGE_ROWS: usize = 512;

/// Where a set stands: its stored (or seeded) cursor and the lowest
/// `time_updated` it may read (the set's seed point, so history older than
/// the seed is never read through the lookback).
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    pub cursor: i64,
    pub floor: i64,
}

impl Plan {
    fn lower(self) -> i64 {
        self.cursor.saturating_sub(LOOKBACK_MS).max(self.floor)
    }
}

/// What one [`read`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// At poller start: give every set that exists and has no cursor its
    /// first cursor (`max(time_updated) + 1`, or `start_ms` when empty) and
    /// read nothing.
    Seed,
    /// A normal query.
    Read,
}

pub struct Context {
    pub pass: Pass,
    pub now_ms: i64,
    /// When the poller started.
    pub start_ms: i64,
    /// Some set already has a cursor (stored or seeded). A set that then
    /// appears in that database is a migration's copy of old history and is
    /// first seen at `max(max(time_updated) + 1, now)`, reading nothing.
    pub seeded_any: bool,
}

/// Reads every table set present in `conn`. `plans` holds each set's
/// cursor; a set without one is on first sight (see [`Pass`] and
/// [`Context::seeded_any`]; in a database no set was seeded in, it starts at
/// `start_ms`, since no history can predate the poller there, and is read at
/// once). `skip` is told the reason of every row skipped.
pub fn read(
    conn: &Connection,
    plans: &HashMap<Set, Plan>,
    ctx: &Context,
    symbols: &SymbolIndexes,
    skip: &mut dyn FnMut(Reason),
) -> Result<Vec<SetRead>, Reason> {
    let tables = table_names(conn).map_err(|_| "master_query_failed")?;
    let mut out = Vec::new();
    for set in Set::ALL {
        if !set.tables().iter().all(|t| tables.contains(*t)) {
            continue;
        }
        let result = match (plans.get(&set), ctx.pass) {
            (Some(_), Pass::Seed) => continue,
            (Some(&plan), Pass::Read) => read_set(conn, set, plan, ctx.now_ms, symbols, skip),
            (None, Pass::Seed) => {
                seed(conn, set, ctx.start_ms, None).map(|cursor| first_sight(set, cursor))
            }
            (None, Pass::Read) if ctx.seeded_any => {
                seed(conn, set, ctx.now_ms, Some(ctx.now_ms)).map(|cursor| first_sight(set, cursor))
            }
            (None, Pass::Read) => {
                // Fresh database: everything from the poller's start is new.
                let plan = Plan {
                    cursor: ctx.start_ms,
                    floor: ctx.start_ms,
                };
                read_set(conn, set, plan, ctx.now_ms, symbols, skip).map(|mut read| {
                    read.first_sight = true;
                    read
                })
            }
        };
        match result {
            Ok(read) => out.push(read),
            // A set that cannot be read this time (a column OpenCode
            // renamed, a corrupt page) never stops the other set.
            Err(_) => skip("set_query_failed"),
        }
    }
    Ok(out)
}

fn table_names(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
    stmt.query_map([], |row| row.get(0))?.collect()
}

fn first_sight(set: Set, cursor_ms: i64) -> SetRead {
    SetRead {
        set,
        cursor_ms,
        floor_ms: cursor_ms,
        first_sight: true,
        events: Vec::new(),
    }
}

/// `max(time_updated) + 1` over the set (so the rows already there are
/// history; `empty_at` when it has none), raised to `at_least` when given.
fn seed(
    conn: &Connection,
    set: Set,
    empty_at: i64,
    at_least: Option<i64>,
) -> rusqlite::Result<i64> {
    let mut max: Option<i64> = None;
    for table in set.tables() {
        // The table name is one of the constants above.
        let rows: Option<i64> = conn.query_row(
            &format!(
                "SELECT MAX(time_updated) FROM \"{table}\" WHERE typeof(time_updated) = 'integer'"
            ),
            [],
            |row| row.get(0),
        )?;
        max = max.max(rows);
    }
    let from_rows = max.map_or(empty_at, |max| max.saturating_add(1));
    Ok(at_least.map_or(from_rows, |floor| from_rows.max(floor)))
}

/// What events inherit from their session row.
#[derive(Debug, Clone, Default)]
struct SessionInfo {
    cwd: Option<String>,
    parent: Option<String>,
    model: Option<String>,
    provider: Option<String>,
}

struct Reader<'a> {
    conn: &'a Connection,
    set: Set,
    now_ms: i64,
    symbols: &'a SymbolIndexes,
    skip: &'a mut dyn FnMut(Reason),
    sessions: HashMap<String, Option<SessionInfo>>,
    out: Vec<Mapped>,
    start_cursor: i64,
    max_row_ms: i64,
    /// The earliest `time_updated` of a row held back for later: the cursor
    /// stays at or before it so the row is read again.
    held_ms: Option<i64>,
}

fn read_set(
    conn: &Connection,
    set: Set,
    plan: Plan,
    now_ms: i64,
    symbols: &SymbolIndexes,
    skip: &mut dyn FnMut(Reason),
) -> rusqlite::Result<SetRead> {
    let mut reader = Reader {
        conn,
        set,
        now_ms,
        symbols,
        skip,
        sessions: HashMap::new(),
        out: Vec::new(),
        start_cursor: plan.cursor,
        max_row_ms: plan.cursor,
        held_ms: None,
    };
    let lower = plan.lower();
    // One read transaction: a consistent snapshot across the three tables.
    conn.execute_batch("BEGIN")?;
    let result = match set {
        Set::V1 => reader.read_v1(lower),
        Set::V2 => reader.read_v2(lower),
    };
    // A read-only connection: this only ends the snapshot.
    let _ = conn.execute_batch("COMMIT");
    result?;
    let mut events = reader.out;
    // Stable: ties keep generation order (session, prompt, pre before post).
    events.sort_by_key(|mapped| mapped.event.timestamp_ms);
    let cursor_ms = match reader.held_ms {
        Some(held) => reader.max_row_ms.min(held).max(reader.start_cursor),
        None => reader.max_row_ms,
    };
    Ok(SetRead {
        set,
        cursor_ms,
        floor_ms: plan.floor,
        first_sight: false,
        events,
    })
}

/// 1 when a V1 message's `data.error` is an object.
const HAS_ERROR: &str =
    "CASE WHEN json_valid(data) THEN json_type(data, '$.error') = 'object' ELSE 0 END";

/// `json_extract(<column>, <path>)`, NULL when the column is not valid JSON.
fn jx(column: &str, path: &str) -> String {
    format!("CASE WHEN json_valid({column}) THEN json_extract({column}, '{path}') END")
}

fn opt_str(row: &Row<'_>, index: usize) -> Option<String> {
    match row.get::<_, Value>(index) {
        Ok(Value::Text(text)) => Some(text),
        _ => None,
    }
}

fn opt_int(row: &Row<'_>, index: usize) -> Option<i64> {
    match row.get::<_, Value>(index) {
        Ok(Value::Integer(n)) => Some(n),
        _ => None,
    }
}

/// The first integer among the exit-code keys, like the plugin's rule.
fn exit_code(row: &Row<'_>, first: usize) -> Option<i64> {
    (first..first + 3).find_map(|i| opt_int(row, i))
}

fn exit_columns(column: &str, base: &str) -> String {
    ["exit_code", "exitCode", "exit"]
        .iter()
        .map(|key| jx(column, &format!("{base}.{key}")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A tool part's state, as far as the poller cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolState {
    Running,
    Completed,
    Error,
}

impl ToolState {
    fn parse(status: &str) -> Option<Self> {
        match status {
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "error" => Some(Self::Error),
            // V1 `pending`, V2 `streaming` and anything new.
            _ => None,
        }
    }
}

/// A tool part row, either layout.
struct ToolRow {
    session: String,
    call_id: Option<String>,
    tool: Option<String>,
    status: Option<String>,
    started_ms: Option<i64>,
    ended_ms: Option<i64>,
    created_ms: i64,
    updated_ms: i64,
    exit: Option<i64>,
}

/// A user message, either layout.
struct UserMessage {
    id: String,
    session: String,
    created_ms: i64,
    /// The `time_updated` that brought the message in (its own, or its
    /// text part's, whichever is later).
    row_ms: i64,
    model: Option<String>,
    provider: Option<String>,
}

/// What ends a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Completed,
    Aborted,
    Failed,
}

impl Reader<'_> {
    fn bump(&mut self, updated_ms: i64) {
        self.max_row_ms = self.max_row_ms.max(updated_ms);
    }

    /// Keeps the cursor from passing a row that is held back.
    fn hold(&mut self, updated_ms: i64) {
        self.held_ms = Some(self.held_ms.map_or(updated_ms, |held| held.min(updated_ms)));
    }

    fn skipped(&mut self, reason: Reason) {
        (self.skip)(reason);
    }

    fn session_table(&self) -> &'static str {
        self.set.tables()[0]
    }

    /// The session row's inheritable fields, looked up once per read.
    fn session(&mut self, id: &str) -> Option<SessionInfo> {
        if let Some(known) = self.sessions.get(id) {
            return known.clone();
        }
        let sql = format!(
            "SELECT directory, parent_id, {}, {} FROM \"{}\" WHERE id = ?1",
            jx("model", "$.id"),
            jx("model", "$.providerID"),
            self.session_table()
        );
        let info = self
            .conn
            .query_row(&sql, [id], |row| Ok(session_info(row)))
            .optional()
            .ok()
            .flatten();
        self.sessions.insert(id.to_owned(), info.clone());
        info
    }

    fn event(
        &mut self,
        session: &str,
        event_type: EventType,
        end_reason: Option<EndReason>,
        timestamp_ms: i64,
        event_id: String,
    ) -> Option<TractionEvent> {
        let timestamp_ms = u64::try_from(timestamp_ms).ok()?;
        let info = self.session(session).unwrap_or_default();
        let local = info.provider.as_deref().is_some_and(is_local_provider);
        Some(TractionEvent {
            schema_version: SCHEMA_VERSION,
            event_id,
            timestamp_ms,
            harness_id: Some(HarnessId::OpenCode),
            session_id: Some(session.to_owned()),
            parent_orchestrator_id: None,
            event_type,
            end_reason,
            cwd: info.cwd,
            project_id: None,
            model_id: None,
            network_class: if local {
                NetworkClass::LocalModel
            } else {
                NetworkClass::CloudApi
            },
            attribution_source: AttributionSource::HarnessDbPoll,
            metrics_only: MetricsOnly::default(),
        })
    }

    /// Validates and keeps `event`. A bad cwd or parent id costs that
    /// field, not the event.
    fn push(&mut self, mut event: TractionEvent, row_ms: i64) {
        loop {
            match event.validate() {
                Ok(()) => break,
                Err(ValidationError::InvalidCwd) if event.cwd.is_some() => event.cwd = None,
                Err(ValidationError::InvalidParentOrchestratorId)
                    if event.parent_orchestrator_id.is_some() =>
                {
                    event.parent_orchestrator_id = None;
                }
                Err(error) => {
                    self.skipped(error.code());
                    return;
                }
            }
        }
        self.out.push(Mapped { event, row_ms });
    }

    fn session_start(&mut self, id: &str, created_ms: i64, updated_ms: i64) {
        let Some(mut event) = self.event(
            id,
            EventType::SessionStart,
            None,
            created_ms,
            derived_event_id(&[HARNESS_ID_PART, id.as_bytes(), b"session_start"]),
        ) else {
            self.skipped("bad_timestamp");
            return;
        };
        let info = self.session(id).unwrap_or_default();
        event.parent_orchestrator_id = info.parent;
        self.push(event, updated_ms);
    }

    fn prompt(&mut self, message: &UserMessage, metrics: Option<TextMetrics>) {
        let Some(mut event) = self.event(
            &message.session,
            EventType::PromptSubmit,
            None,
            message.created_ms,
            prompt_event_id(&message.session, &message.id),
        ) else {
            self.skipped("bad_timestamp");
            return;
        };
        let provider = message.provider.as_deref();
        if provider.is_some_and(is_local_provider) {
            event.network_class = NetworkClass::LocalModel;
        }
        let info = self.session(&message.session).unwrap_or_default();
        event.model_id = message
            .model
            .clone()
            .or(info.model)
            .and_then(capped_identifier);
        if let Some(metrics) = metrics {
            event.metrics_only.prompt_char_len = Some(metrics.prompt_char_len);
            event.metrics_only.has_stacktrace = Some(metrics.has_stacktrace);
            event.metrics_only.repo_symbol_hits = self
                .symbols
                .hits_at(event.cwd.as_deref(), &metrics.candidates);
        }
        self.push(event, message.row_ms);
    }

    fn tool(&mut self, row: ToolRow) {
        let Some(state) = row.status.as_deref().and_then(ToolState::parse) else {
            return;
        };
        let Some(call_id) = row.call_id.filter(|id| !id.is_empty()) else {
            self.skipped("no_call_id");
            return;
        };
        let tool = row.tool.and_then(capped_identifier);
        let start = row.started_ms.unwrap_or(row.created_ms);
        let end = row.ended_ms.unwrap_or(row.updated_ms);
        let mut phases = vec![(EventType::ToolPre, start)];
        match state {
            ToolState::Running => {}
            ToolState::Completed => phases.push((EventType::ToolPost, end.max(start))),
            ToolState::Error => phases.push((EventType::ToolFail, end.max(start))),
        }
        for (phase, at) in phases {
            let Some(mut event) = self.event(
                &row.session,
                phase,
                None,
                at,
                tool_event_id(&row.session, &call_id, phase),
            ) else {
                self.skipped("bad_timestamp");
                continue;
            };
            event.metrics_only.tool_name = tool.clone();
            if phase == EventType::ToolPost {
                event.metrics_only.exit_code = row.exit;
            }
            self.push(event, row.updated_ms);
        }
    }

    fn turn(&mut self, session: &str, message_id: &str, turn: Turn, at_ms: i64, row_ms: i64) {
        let (event_type, end_reason, kind): (_, _, &[u8]) = match turn {
            Turn::Completed => (EventType::TurnEnd, Some(EndReason::Completed), b"turn_end"),
            Turn::Aborted => (EventType::TurnEnd, Some(EndReason::Aborted), b"turn_abort"),
            Turn::Failed => (EventType::StopFailure, None, b"stop_failure"),
        };
        let id = derived_event_id(&[
            HARNESS_ID_PART,
            session.as_bytes(),
            message_id.as_bytes(),
            kind,
        ]);
        match self.event(session, event_type, end_reason, at_ms, id) {
            Some(event) => self.push(event, row_ms),
            None => self.skipped("bad_timestamp"),
        }
    }

    fn paged<T>(
        &mut self,
        table: &Table<'_>,
        lower: i64,
        map: impl Fn(&Row<'_>) -> rusqlite::Result<T>,
        mut each: impl FnMut(&mut Self, T),
    ) -> rusqlite::Result<()> {
        paged(self.conn, table, lower, map, |updated, row| {
            self.bump(updated);
            match row {
                Ok(payload) => each(self, payload),
                Err(_) => self.skipped("invalid_row"),
            }
        })
    }

    // ---- V1 ----

    fn read_v1(&mut self, lower: i64) -> rusqlite::Result<()> {
        let conn = self.conn;
        // Sessions.
        let select = format!(
            "SELECT id, directory, parent_id, {}, {}, time_created, time_updated FROM session",
            jx("model", "$.id"),
            jx("model", "$.providerID")
        );
        self.paged(
            &Table {
                select: &select,
                filter: "",
                pk: "id",
            },
            lower,
            |row| {
                let id: String = row.get(0)?;
                let info = SessionInfo {
                    cwd: opt_str(row, 1),
                    parent: opt_str(row, 2),
                    model: opt_str(row, 3),
                    provider: opt_str(row, 4),
                };
                Ok((id, info, row.get::<_, i64>(5)?, row.get::<_, i64>(6)?))
            },
            |reader, (id, info, created, updated)| {
                reader.sessions.insert(id.clone(), Some(info));
                reader.session_start(&id, created, updated);
            },
        )?;

        // Messages: user prompts and assistant turn ends.
        let data = "data";
        let select = format!(
            "SELECT id, session_id, time_created, time_updated, {role}, {finish}, {error_name},
                    {completed}, {model_id}, {provider_id}, {has_error}
             FROM message",
            role = jx(data, "$.role"),
            finish = jx(data, "$.finish"),
            error_name = jx(data, "$.error.name"),
            completed = jx(data, "$.time.completed"),
            model_id = jx(data, "$.model.modelID"),
            provider_id = jx(data, "$.model.providerID"),
            has_error = HAS_ERROR,
        );
        let mut users: Vec<UserMessage> = Vec::new();
        self.paged(
            &Table {
                select: &select,
                filter: "",
                pk: "id",
            },
            lower,
            |row| {
                Ok(V1Message {
                    id: row.get(0)?,
                    session: row.get(1)?,
                    created_ms: row.get(2)?,
                    updated_ms: row.get(3)?,
                    role: opt_str(row, 4),
                    finish: opt_str(row, 5),
                    error_name: opt_str(row, 6),
                    completed_ms: opt_int(row, 7),
                    model: opt_str(row, 8),
                    provider: opt_str(row, 9),
                    has_error: opt_int(row, 10) == Some(1),
                })
            },
            |reader, message| match message.role.as_deref() {
                Some("user") => users.push(message.into_user()),
                Some("assistant") => {
                    let turn = match (&message.error_name, message.has_error, &message.finish) {
                        (Some(name), _, _) if name == "MessageAbortedError" => Some(Turn::Aborted),
                        (_, true, _) => Some(Turn::Failed),
                        (None, false, Some(finish)) => match finish.as_str() {
                            "tool-calls" => None,
                            "error" => Some(Turn::Failed),
                            _ => Some(Turn::Completed),
                        },
                        _ => None,
                    };
                    if let Some(turn) = turn {
                        let at = message.completed_ms.unwrap_or(message.updated_ms);
                        reader.turn(&message.session, &message.id, turn, at, message.updated_ms);
                    }
                }
                _ => {}
            },
        )?;

        // Text parts touch their (user) message, which may not have been
        // updated since; tool parts map.
        let select = "SELECT message_id, time_updated FROM part";
        let filter = format!("{} = 'text' AND ", jx("data", "$.type"));
        let mut touched: Vec<(String, i64)> = Vec::new();
        self.paged(
            &Table {
                select,
                filter: &filter,
                pk: "id",
            },
            lower,
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            |_, (message_id, part_ms)| touched.push((message_id, part_ms)),
        )?;
        for (message_id, part_ms) in touched {
            if let Some(user) = users.iter_mut().find(|user| user.id == message_id) {
                user.row_ms = user.row_ms.max(part_ms);
                continue;
            }
            let sql = format!(
                "SELECT id, session_id, time_created, time_updated, {role}, {finish}, {error_name},
                        {completed}, {model_id}, {provider_id}, 0
                 FROM message WHERE id = ?1",
                role = jx("data", "$.role"),
                finish = jx("data", "$.finish"),
                error_name = jx("data", "$.error.name"),
                completed = jx("data", "$.time.completed"),
                model_id = jx("data", "$.model.modelID"),
                provider_id = jx("data", "$.model.providerID"),
            );
            let found = conn
                .query_row(&sql, [&message_id], |row| {
                    Ok(V1Message {
                        id: row.get(0)?,
                        session: row.get(1)?,
                        created_ms: row.get(2)?,
                        updated_ms: row.get(3)?,
                        role: opt_str(row, 4),
                        finish: None,
                        error_name: None,
                        completed_ms: None,
                        model: opt_str(row, 8),
                        provider: opt_str(row, 9),
                        has_error: false,
                    })
                })
                .optional();
            let found = match found {
                Ok(found) => found,
                Err(
                    rusqlite::Error::InvalidColumnType(..)
                    | rusqlite::Error::IntegralValueOutOfRange(..)
                    | rusqlite::Error::FromSqlConversionFailure(..),
                ) => {
                    self.skipped("invalid_row");
                    continue;
                }
                Err(error) => return Err(error),
            };
            if let Some(message) = found
                && message.role.as_deref() == Some("user")
            {
                let mut user = message.into_user();
                user.row_ms = user.row_ms.max(part_ms);
                users.push(user);
            }
        }
        for user in users {
            let texts = self.v1_texts(&user.id)?;
            if texts.is_empty() && self.now_ms.saturating_sub(user.created_ms) < TEXT_PART_GRACE_MS
            {
                // The text part is still being written: hold the prompt
                // back, and keep the cursor from passing it so it is read
                // again (the part's arrival, or the grace running out,
                // releases it).
                self.hold(user.row_ms);
                continue;
            }
            let metrics = (!texts.is_empty()).then(|| content_metrics::measure(&texts.join("\n")));
            self.prompt(&user, metrics);
        }

        let select = format!(
            "SELECT session_id, {call}, {tool}, {status}, {start}, {end}, time_created, time_updated, {exits}
             FROM part",
            call = jx("data", "$.callID"),
            tool = jx("data", "$.tool"),
            status = jx("data", "$.state.status"),
            start = jx("data", "$.state.time.start"),
            end = jx("data", "$.state.time.end"),
            exits = exit_columns("data", "$.state.metadata"),
        );
        let filter = format!("{} = 'tool' AND ", jx("data", "$.type"));
        self.paged(
            &Table {
                select: &select,
                filter: &filter,
                pk: "id",
            },
            lower,
            tool_row,
            Self::tool,
        )
    }

    /// A V1 user message's text parts, decoded from the JSON quotes
    /// `opencode run` wraps around its message.
    fn v1_texts(&mut self, message_id: &str) -> rusqlite::Result<Vec<String>> {
        let sql = format!(
            "SELECT {text}, {synthetic}, {ignored} FROM part
             WHERE message_id = ?1 AND {ty} = 'text' ORDER BY time_created, id",
            text = jx("data", "$.text"),
            synthetic = jx("data", "$.synthetic"),
            ignored = jx("data", "$.ignored"),
            ty = jx("data", "$.type"),
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query([message_id])?;
        let mut texts = Vec::new();
        while let Some(row) = rows.next()? {
            let flagged = matches!(opt_int(row, 1), Some(1)) || matches!(opt_int(row, 2), Some(1));
            if flagged {
                continue;
            }
            if let Some(text) = opt_str(row, 0) {
                texts.push(unquote(text));
            }
        }
        Ok(texts)
    }

    // ---- V2 ----

    fn read_v2(&mut self, lower: i64) -> rusqlite::Result<()> {
        let select = format!(
            "SELECT id, directory, parent_id, {}, {}, time_created, time_updated FROM session_v2",
            jx("model", "$.id"),
            jx("model", "$.providerID")
        );
        self.paged(
            &Table {
                select: &select,
                filter: "",
                pk: "id",
            },
            lower,
            |row| {
                let id: String = row.get(0)?;
                let info = SessionInfo {
                    cwd: opt_str(row, 1),
                    parent: opt_str(row, 2),
                    model: opt_str(row, 3),
                    provider: opt_str(row, 4),
                };
                Ok((id, info, row.get::<_, i64>(5)?, row.get::<_, i64>(6)?))
            },
            |reader, (id, info, created, updated)| {
                reader.sessions.insert(id.clone(), Some(info));
                reader.session_start(&id, created, updated);
            },
        )?;

        let select = format!(
            "SELECT id, session_id, type, time_created, time_updated,
                    CASE WHEN type = 'user' THEN {text} END, {outcome}
             FROM session_message",
            text = jx("data", "$.text"),
            outcome = jx("data", "$.outcome"),
        );
        self.paged(
            &Table {
                select: &select,
                filter: "",
                pk: "id",
            },
            lower,
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    opt_str(row, 5),
                    opt_str(row, 6),
                ))
            },
            |reader, (id, session, kind, created, updated, text, outcome)| match kind.as_str() {
                "user" => {
                    let metrics = text.as_deref().map(content_metrics::measure);
                    let message = UserMessage {
                        id,
                        session,
                        created_ms: created,
                        row_ms: updated,
                        model: None,
                        provider: None,
                    };
                    reader.prompt(&message, metrics);
                }
                "idle" => {
                    let turn = match outcome.as_deref() {
                        Some("succeeded") => Some(Turn::Completed),
                        Some("interrupted") => Some(Turn::Aborted),
                        Some("failed") => Some(Turn::Failed),
                        _ => None,
                    };
                    if let Some(turn) = turn {
                        reader.turn(&session, &id, turn, created, updated);
                    }
                }
                _ => {}
            },
        )?;

        let select = format!(
            "SELECT session_id, call_id, {name}, {status}, {ran}, {completed}, time_created, time_updated, {exits}
             FROM session_part",
            name = jx("data", "$.name"),
            status = jx("data", "$.state.status"),
            ran = jx("data", "$.time.ran"),
            completed = jx("data", "$.time.completed"),
            exits = exit_columns("data", "$.state.metadata"),
        );
        self.paged(
            &Table {
                select: &select,
                filter: "type = 'tool' AND ",
                pk: "message_id, ordinal",
            },
            lower,
            tool_row,
            Self::tool,
        )
    }
}

struct V1Message {
    id: String,
    session: String,
    created_ms: i64,
    updated_ms: i64,
    role: Option<String>,
    finish: Option<String>,
    error_name: Option<String>,
    completed_ms: Option<i64>,
    model: Option<String>,
    provider: Option<String>,
    has_error: bool,
}

impl V1Message {
    fn into_user(self) -> UserMessage {
        UserMessage {
            id: self.id,
            session: self.session,
            created_ms: self.created_ms,
            row_ms: self.updated_ms,
            model: self.model,
            provider: self.provider,
        }
    }
}

fn session_info(row: &Row<'_>) -> SessionInfo {
    SessionInfo {
        cwd: opt_str(row, 0),
        parent: opt_str(row, 1),
        model: opt_str(row, 2),
        provider: opt_str(row, 3),
    }
}

/// Columns: session, call id, tool, status, start, end, created, updated,
/// then the three exit-code candidates.
fn tool_row(row: &Row<'_>) -> rusqlite::Result<ToolRow> {
    Ok(ToolRow {
        session: row.get(0)?,
        call_id: opt_str(row, 1),
        tool: opt_str(row, 2),
        status: opt_str(row, 3),
        started_ms: opt_int(row, 4),
        ended_ms: opt_int(row, 5),
        created_ms: row.get(6)?,
        updated_ms: row.get(7)?,
        exit: exit_code(row, 8),
    })
}

/// One table query: `select` (through `FROM <table>`), an optional extra
/// `filter` (ending in `AND `) and the primary key to order ties by.
struct Table<'a> {
    select: &'a str,
    filter: &'a str,
    pk: &'a str,
}

/// Walks integer timestamps in pages. If the last millisecond has more
/// rows, finish that millisecond before advancing. The key is read even
/// when a payload column cannot be decoded.
fn paged<T>(
    conn: &Connection,
    table: &Table<'_>,
    mut lower: i64,
    map: impl Fn(&Row<'_>) -> rusqlite::Result<T>,
    mut each: impl FnMut(i64, rusqlite::Result<T>),
) -> rusqlite::Result<()> {
    let page_sql = format!(
        "{} WHERE {}time_updated >= ?1 AND typeof(time_updated) = 'integer'
         ORDER BY time_updated, {} LIMIT ?2",
        table.select, table.filter, table.pk
    );
    let exact_sql = format!(
        "{} WHERE {}time_updated = ?1 AND typeof(time_updated) = 'integer'
         ORDER BY {} LIMIT -1 OFFSET ?2",
        table.select, table.filter, table.pk
    );
    let mut page = conn.prepare(&page_sql)?;
    let mut exact = conn.prepare(&exact_sql)?;
    loop {
        let mut rows = page.query(params![lower, PAGE_ROWS as i64])?;
        let (mut count, mut ties, mut boundary) = (0, 0, lower);
        while let Some(row) = rows.next()? {
            let updated = row.get("time_updated")?;
            if boundary != updated {
                boundary = updated;
                ties = 0;
            }
            ties += 1;
            count += 1;
            each(updated, map(row));
        }
        if count < PAGE_ROWS {
            return Ok(());
        }
        let mut rows = exact.query(params![boundary, ties])?;
        while let Some(row) = rows.next()? {
            each(boundary, map(row));
        }
        let Some(next) = boundary.checked_add(1) else {
            return Ok(());
        };
        lower = next;
    }
}

/// `opencode run` 1.x stores its message wrapped in JSON quotes
/// (`"\"hello\""`): text that parses as one JSON string is that string.
fn unquote(text: String) -> String {
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        serde_json::from_str::<String>(&text).unwrap_or(text)
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_quotes_around_a_whole_message_are_removed_once() {
        assert_eq!(unquote("\"hello \\\"x\\\"\"".to_owned()), "hello \"x\"");
        assert_eq!(unquote("say \"hi\"".to_owned()), "say \"hi\"");
        assert_eq!(unquote("\"unterminated".to_owned()), "\"unterminated");
        assert_eq!(unquote("\"".to_owned()), "\"");
    }

    #[test]
    fn a_malformed_payload_does_not_stall_paging_at_its_timestamp() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE messages (id INTEGER PRIMARY KEY, time_updated, time_created)",
        )
        .unwrap();
        for i in 0..=PAGE_ROWS + 2 {
            let updated = if i < PAGE_ROWS + 1 { 100 } else { 200 };
            let created = (i != PAGE_ROWS - 1).then_some(i as i64);
            conn.execute(
                "INSERT INTO messages VALUES (?1, ?2, ?3)",
                params![i as i64, updated, created],
            )
            .unwrap();
        }
        let mut rows = Vec::new();
        paged(
            &conn,
            &Table {
                select: "SELECT time_created, time_updated FROM messages",
                filter: "",
                pk: "id",
            },
            100,
            |row| row.get::<_, i64>(0),
            |updated, result| rows.push((updated, result.ok())),
        )
        .unwrap();
        assert_eq!(rows.len(), PAGE_ROWS + 3);
        assert_eq!(rows[PAGE_ROWS - 1], (100, None));
        assert_eq!(rows[PAGE_ROWS], (100, Some(PAGE_ROWS as i64)));
        assert_eq!(rows[PAGE_ROWS + 1], (200, Some(PAGE_ROWS as i64 + 1)));
    }

    #[test]
    fn set_keys_round_trip() {
        for set in Set::ALL {
            assert_eq!(Set::from_key(set.as_str()), Some(set));
        }
        assert_eq!(Set::from_key("v3"), None);
    }
}
