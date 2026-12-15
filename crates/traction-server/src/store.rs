//! Typed-column storage of Work Buckets and Activity Rollups. A row converts
//! back to exactly the struct that was stored, so the later submission
//! cross-check is plain struct equality. Runtime `sqlx::query` only.

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction};
use traction_core::sync::TimelineMark;
use traction_core::{ActivityRollup, CategoryShareMilli, StruggleAxes, TelemetryTier, WorkBucket};

pub(crate) async fn read_snapshot(
    pool: &PgPool,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    pool.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
}

/// A value Postgres' `BIGINT` cannot hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRange;

fn to_i64(value: u64) -> Result<i64, OutOfRange> {
    i64::try_from(value).map_err(|_| OutOfRange)
}

fn to_u64(value: i64) -> Result<u64, OutOfRange> {
    u64::try_from(value).map_err(|_| OutOfRange)
}

fn to_u32(value: i64) -> Result<u32, OutOfRange> {
    u32::try_from(value).map_err(|_| OutOfRange)
}

fn tier_text(tier: TelemetryTier) -> &'static str {
    match tier {
        TelemetryTier::Full => "full",
        TelemetryTier::Reduced => "reduced",
        TelemetryTier::IdleOnly => "idle_only",
        TelemetryTier::None => "none",
    }
}

fn tier_from(text: &str) -> Result<TelemetryTier, OutOfRange> {
    match text {
        "full" => Ok(TelemetryTier::Full),
        "reduced" => Ok(TelemetryTier::Reduced),
        "idle_only" => Ok(TelemetryTier::IdleOnly),
        "none" => Ok(TelemetryTier::None),
        _ => Err(OutOfRange),
    }
}

#[derive(FromRow)]
pub struct BucketRow {
    project_id: String,
    minute_start_ms: i64,
    ruleset_id: String,
    agent_compute_sec: i64,
    idle_autonomous_sec: i64,
    human_active_sec: i64,
    permission_wait_ms: i64,
    commits_human: i64,
    commits_agent: i64,
    injected_hid_detected: bool,
    auto_approver_suspected: bool,
    telemetry_tier: String,
    tier_limited: bool,
    axis_steering: i64,
    axis_specificity: i64,
    axis_friction: i64,
    axis_comfort_delta: i64,
    verified_struggle: i64,
    struggle_credit_sec: i64,
    file_mutations: Option<i64>,
    agent_cloud_sec: Option<i64>,
}

impl BucketRow {
    pub fn into_bucket(self) -> Result<WorkBucket, OutOfRange> {
        Ok(WorkBucket {
            project_id: self.project_id,
            minute_start_ms: to_u64(self.minute_start_ms)?,
            ruleset_id: self.ruleset_id,
            agent_compute_sec: to_u32(self.agent_compute_sec)?,
            idle_autonomous_sec: to_u32(self.idle_autonomous_sec)?,
            human_active_sec: to_u32(self.human_active_sec)?,
            permission_wait_ms: to_u64(self.permission_wait_ms)?,
            commits_human: to_u32(self.commits_human)?,
            commits_agent: to_u32(self.commits_agent)?,
            injected_hid_detected: self.injected_hid_detected,
            auto_approver_suspected: self.auto_approver_suspected,
            telemetry_tier: tier_from(&self.telemetry_tier)?,
            tier_limited: self.tier_limited,
            struggle_axes: StruggleAxes {
                steering: to_u32(self.axis_steering)?,
                specificity: to_u32(self.axis_specificity)?,
                friction: to_u32(self.axis_friction)?,
                comfort_delta: to_u32(self.axis_comfort_delta)?,
            },
            verified_struggle: to_u32(self.verified_struggle)?,
            struggle_credit_sec: to_u32(self.struggle_credit_sec)?,
            file_mutations: self.file_mutations.map(to_u32).transpose()?,
            agent_cloud_sec: self.agent_cloud_sec.map(to_u32).transpose()?,
        })
    }
}

#[derive(Debug)]
pub enum StoreError {
    OutOfRange,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl From<OutOfRange> for StoreError {
    fn from(_: OutOfRange) -> Self {
        Self::OutOfRange
    }
}

/// The timing tags of a bucket (spec S2, Q11). They are set when the bucket
/// is first anchored and never change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timing {
    /// A `realtime` bucket first anchored later than `MAX_ANCHOR_LAG` after
    /// its minute ended.
    pub late_anchor: bool,
    /// Sent in an `offline_buffered` request: Logged Hours only, never proof
    /// of timing.
    pub offline_buffered: bool,
}

fn column<'a, Row, T>(rows: &'a [Row], get: impl FnMut(&'a Row) -> T) -> Vec<T> {
    rows.iter().map(get).collect()
}

/// Stores one Timeline Mark (unsigned); `false` when already stored.
pub async fn insert_mark(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    mark: &TimelineMark,
) -> Result<bool, StoreError> {
    Ok(insert_marks(conn, user_id, device_id, std::slice::from_ref(mark)).await? == 1)
}

/// Inserts a heartbeat's Timeline Marks and returns the number of new rows.
pub(crate) async fn insert_marks(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    marks: &[TimelineMark],
) -> Result<u64, StoreError> {
    if marks.is_empty() {
        return Ok(0);
    }
    let minutes = marks
        .iter()
        .map(|m| to_i64(m.minute_start_ms))
        .collect::<Result<Vec<_>, _>>()?;
    // JSON arrays preserve each mark's harness list, including empty lists
    // and differing lengths, when bound as one Postgres array.
    let result = sqlx::query(
        "INSERT INTO timeline_marks (user_id, device_id, project_id, minute_start_ms,
            mutations_manual, mutations_harness, turns_started, tool_failures, harnesses)
         SELECT $1, $2, project_id, minute_start_ms, mutations_manual, mutations_harness,
                turns_started, tool_failures, ARRAY(SELECT jsonb_array_elements_text(harnesses))
         FROM UNNEST($3::text[], $4::bigint[], $5::bigint[], $6::bigint[],
                     $7::bigint[], $8::bigint[], $9::jsonb[])
            AS mark(project_id, minute_start_ms, mutations_manual, mutations_harness,
                    turns_started, tool_failures, harnesses)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(column(marks, |m| m.project_id.as_str()))
    .bind(minutes)
    .bind(column(marks, |m| i64::from(m.mutations_manual)))
    .bind(column(marks, |m| i64::from(m.mutations_harness)))
    .bind(column(marks, |m| i64::from(m.turns_started)))
    .bind(column(marks, |m| i64::from(m.tool_failures)))
    .bind(column(marks, |m| Json(&m.harnesses)))
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Stores one bucket; `false` when that `(device, project, minute, ruleset)`
/// was already stored (stored rows never change).
pub async fn insert_bucket(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    b: &WorkBucket,
) -> Result<bool, StoreError> {
    insert_bucket_timed(conn, user_id, device_id, b, Timing::default()).await
}

/// [`insert_bucket`] with the timing tags set when the bucket is first anchored.
pub async fn insert_bucket_timed(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    b: &WorkBucket,
    timing: Timing,
) -> Result<bool, StoreError> {
    Ok(insert_buckets(conn, user_id, device_id, &[(b, timing)]).await? == 1)
}

/// Inserts a heartbeat's Work Buckets and returns the number of new rows.
pub(crate) async fn insert_buckets(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    buckets: &[(&WorkBucket, Timing)],
) -> Result<u64, StoreError> {
    if buckets.is_empty() {
        return Ok(0);
    }
    let minutes = buckets
        .iter()
        .map(|(b, _)| to_i64(b.minute_start_ms))
        .collect::<Result<Vec<_>, _>>()?;
    let wait_ms = buckets
        .iter()
        .map(|(b, _)| to_i64(b.permission_wait_ms))
        .collect::<Result<Vec<_>, _>>()?;
    // One array per column keeps the number of bind parameters constant,
    // even when the heartbeat carries a large offline backlog.
    let result = sqlx::query(
        "INSERT INTO work_buckets (user_id, device_id, project_id, minute_start_ms, ruleset_id,
            agent_compute_sec, idle_autonomous_sec, human_active_sec, permission_wait_ms,
            commits_human, commits_agent, injected_hid_detected, auto_approver_suspected,
            telemetry_tier, tier_limited, axis_steering, axis_specificity, axis_friction,
            axis_comfort_delta, verified_struggle, struggle_credit_sec,
            late_anchor, offline_buffered, file_mutations, agent_cloud_sec)
         SELECT $1, $2, bucket.*
         FROM UNNEST($3::text[], $4::bigint[], $5::text[], $6::bigint[], $7::bigint[],
                     $8::bigint[], $9::bigint[], $10::bigint[], $11::bigint[],
                     $12::boolean[], $13::boolean[], $14::text[], $15::boolean[],
                     $16::bigint[], $17::bigint[], $18::bigint[], $19::bigint[],
                     $20::bigint[], $21::bigint[], $22::boolean[], $23::boolean[],
                     $24::bigint[], $25::bigint[]) AS bucket
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(column(buckets, |(b, _)| b.project_id.as_str()))
    .bind(minutes)
    .bind(column(buckets, |(b, _)| b.ruleset_id.as_str()))
    .bind(column(buckets, |(b, _)| i64::from(b.agent_compute_sec)))
    .bind(column(buckets, |(b, _)| i64::from(b.idle_autonomous_sec)))
    .bind(column(buckets, |(b, _)| i64::from(b.human_active_sec)))
    .bind(wait_ms)
    .bind(column(buckets, |(b, _)| i64::from(b.commits_human)))
    .bind(column(buckets, |(b, _)| i64::from(b.commits_agent)))
    .bind(column(buckets, |(b, _)| b.injected_hid_detected))
    .bind(column(buckets, |(b, _)| b.auto_approver_suspected))
    .bind(column(buckets, |(b, _)| tier_text(b.telemetry_tier)))
    .bind(column(buckets, |(b, _)| b.tier_limited))
    .bind(column(buckets, |(b, _)| {
        i64::from(b.struggle_axes.steering)
    }))
    .bind(column(buckets, |(b, _)| {
        i64::from(b.struggle_axes.specificity)
    }))
    .bind(column(buckets, |(b, _)| {
        i64::from(b.struggle_axes.friction)
    }))
    .bind(column(buckets, |(b, _)| {
        i64::from(b.struggle_axes.comfort_delta)
    }))
    .bind(column(buckets, |(b, _)| i64::from(b.verified_struggle)))
    .bind(column(buckets, |(b, _)| i64::from(b.struggle_credit_sec)))
    .bind(column(buckets, |(_, timing)| timing.late_anchor))
    .bind(column(buckets, |(_, timing)| timing.offline_buffered))
    .bind(column(buckets, |(b, _)| b.file_mutations.map(i64::from)))
    .bind(column(buckets, |(b, _)| b.agent_cloud_sec.map(i64::from)))
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// A device's stored buckets, oldest first.
pub async fn fetch_buckets(
    conn: &mut PgConnection,
    device_id: &str,
) -> Result<Vec<WorkBucket>, StoreError> {
    let rows: Vec<BucketRow> = sqlx::query_as(
        "SELECT project_id, minute_start_ms, ruleset_id, agent_compute_sec, idle_autonomous_sec,
                human_active_sec, permission_wait_ms, commits_human, commits_agent,
                injected_hid_detected, auto_approver_suspected, telemetry_tier, tier_limited,
                axis_steering, axis_specificity, axis_friction, axis_comfort_delta,
                verified_struggle, struggle_credit_sec, file_mutations, agent_cloud_sec
         FROM work_buckets WHERE device_id = $1 ORDER BY minute_start_ms, project_id",
    )
    .bind(device_id)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| r.into_bucket().map_err(StoreError::from))
        .collect()
}

#[derive(FromRow)]
pub struct RollupRow {
    window_start_ms: i64,
    ruleset_id: String,
    minutes_observed: i64,
    share_ide: i64,
    share_terminal: i64,
    share_browser: i64,
    share_ai_desktop: i64,
    share_other: i64,
    switch_rate_milli: i64,
    mean_cadence_entropy_milli: Option<i64>,
    injected_ratio_milli: Option<i64>,
    telemetry_tier: String,
}

impl RollupRow {
    pub fn into_rollup(self) -> Result<ActivityRollup, OutOfRange> {
        Ok(ActivityRollup {
            window_start_ms: to_u64(self.window_start_ms)?,
            ruleset_id: self.ruleset_id,
            minutes_observed: to_u32(self.minutes_observed)?,
            category_share_milli: CategoryShareMilli {
                ide: to_u32(self.share_ide)?,
                terminal: to_u32(self.share_terminal)?,
                browser: to_u32(self.share_browser)?,
                ai_desktop: to_u32(self.share_ai_desktop)?,
                other: to_u32(self.share_other)?,
            },
            switch_rate_milli: to_u32(self.switch_rate_milli)?,
            mean_cadence_entropy_milli: self.mean_cadence_entropy_milli.map(to_u32).transpose()?,
            injected_ratio_milli: self.injected_ratio_milli.map(to_u32).transpose()?,
            telemetry_tier: tier_from(&self.telemetry_tier)?,
        })
    }
}

pub async fn insert_rollup(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    rollup: &ActivityRollup,
) -> Result<bool, StoreError> {
    Ok(insert_rollups(conn, user_id, device_id, std::slice::from_ref(rollup)).await? == 1)
}

/// Inserts a heartbeat's Activity Rollups and returns the number of new rows.
pub(crate) async fn insert_rollups(
    conn: &mut PgConnection,
    user_id: &str,
    device_id: &str,
    rollups: &[ActivityRollup],
) -> Result<u64, StoreError> {
    if rollups.is_empty() {
        return Ok(0);
    }
    let windows = rollups
        .iter()
        .map(|r| to_i64(r.window_start_ms))
        .collect::<Result<Vec<_>, _>>()?;
    let result = sqlx::query(
        "INSERT INTO activity_rollups (user_id, device_id, window_start_ms, ruleset_id,
            minutes_observed, share_ide, share_terminal, share_browser, share_ai_desktop,
            share_other, switch_rate_milli, mean_cadence_entropy_milli, injected_ratio_milli,
            telemetry_tier)
         SELECT $1, $2, rollup.*
         FROM UNNEST($3::bigint[], $4::text[], $5::bigint[], $6::bigint[], $7::bigint[],
                     $8::bigint[], $9::bigint[], $10::bigint[], $11::bigint[], $12::bigint[],
                     $13::bigint[], $14::text[]) AS rollup
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(device_id)
    .bind(windows)
    .bind(column(rollups, |r| r.ruleset_id.as_str()))
    .bind(column(rollups, |r| i64::from(r.minutes_observed)))
    .bind(column(rollups, |r| i64::from(r.category_share_milli.ide)))
    .bind(column(rollups, |r| {
        i64::from(r.category_share_milli.terminal)
    }))
    .bind(column(rollups, |r| {
        i64::from(r.category_share_milli.browser)
    }))
    .bind(column(rollups, |r| {
        i64::from(r.category_share_milli.ai_desktop)
    }))
    .bind(column(rollups, |r| i64::from(r.category_share_milli.other)))
    .bind(column(rollups, |r| i64::from(r.switch_rate_milli)))
    .bind(column(rollups, |r| {
        r.mean_cadence_entropy_milli.map(i64::from)
    }))
    .bind(column(rollups, |r| r.injected_ratio_milli.map(i64::from)))
    .bind(column(rollups, |r| tier_text(r.telemetry_tier)))
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn fetch_rollups(
    conn: &mut PgConnection,
    device_id: &str,
) -> Result<Vec<ActivityRollup>, StoreError> {
    let rows: Vec<RollupRow> = sqlx::query_as(
        "SELECT window_start_ms, ruleset_id, minutes_observed, share_ide, share_terminal,
                share_browser, share_ai_desktop, share_other, switch_rate_milli,
                mean_cadence_entropy_milli, injected_ratio_milli, telemetry_tier
         FROM activity_rollups WHERE device_id = $1 ORDER BY window_start_ms",
    )
    .bind(device_id)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| r.into_rollup().map_err(StoreError::from))
        .collect()
}
