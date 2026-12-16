//! Read-time Build Stories and debugging/verification from synced Work Buckets.

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::PgConnection;
use traction_core::{KNOWN_RULESETS, MINUTE_MS, VERIFICATION_LOOP_FRICTION_MILLI};

use crate::aliases::AliasMap;

const LOOKBACK_MS: i64 = 7 * 24 * 60 * MINUTE_MS as i64;

#[derive(Default, Serialize, sqlx::FromRow)]
pub(crate) struct Craft {
    pub(crate) verification_loop_minute_start_ms: Option<i64>,
    verification_loop_minutes: i64,
    rework_signal_minutes: i64,
    limited_presence: bool,
    change_counts_unavailable: bool,
}

#[derive(sqlx::FromRow)]
struct ProjectCraft {
    project_id: String,
    #[sqlx(flatten)]
    craft: Craft,
}

/// Scan seven days ending at the latest eligible synced minute. Use the
/// same original Project set for the bound and the evidence rows. Neither
/// unsigned Timeline Marks nor submission data take part in this read.
pub(crate) async fn project_craft_in(
    conn: &mut PgConnection,
    user_id: &str,
    aliases: &AliasMap,
    allowed: Option<&[String]>,
) -> Result<BTreeMap<String, Craft>, sqlx::Error> {
    let latest: Option<i64> = sqlx::query_scalar(
        "SELECT minute_start_ms FROM work_buckets
         WHERE user_id = $1 AND ($2::text[] IS NULL OR project_id = ANY($2))
         ORDER BY minute_start_ms DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(allowed)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(latest) = latest else {
        return Ok(BTreeMap::new());
    };
    let (from_ids, root_ids): (Vec<_>, Vec<_>) = aliases
        .sources()
        .map(|id| (id, aliases.resolve(id)))
        .unzip();
    let (ruleset_ids, rework_values): (Vec<_>, Vec<_>) = KNOWN_RULESETS
        .iter()
        .map(|rules| (rules.ruleset_id, i64::from(rules.friction_revert_milli)))
        .unzip();

    let rows: Vec<ProjectCraft> = sqlx::query_as(
        "WITH project_minutes AS (
            SELECT COALESCE(a.root_id, b.project_id) AS project_id, b.minute_start_ms,
                   bool_or(b.axis_friction = $5) AS verification_loop,
                   bool_or(b.axis_friction = r.rework_milli) AS rework,
                   bool_or(b.telemetry_tier <> 'full' OR b.tier_limited) AS limited_presence,
                   bool_or(b.file_mutations IS NULL) AS change_counts_unavailable
            FROM work_buckets b
            JOIN unnest($6::text[], $7::bigint[]) AS r(id, rework_milli) ON r.id = b.ruleset_id
            LEFT JOIN unnest($8::text[], $9::text[]) AS a(from_id, root_id) ON a.from_id = b.project_id
            WHERE b.user_id = $1 AND ($2::text[] IS NULL OR b.project_id = ANY($2))
              AND b.minute_start_ms >= $3 AND b.minute_start_ms < $4
            GROUP BY 1, 2
         )
         SELECT project_id,
                max(minute_start_ms) FILTER (WHERE verification_loop) AS verification_loop_minute_start_ms,
                count(*) FILTER (WHERE verification_loop) AS verification_loop_minutes,
                count(*) FILTER (WHERE rework AND NOT verification_loop) AS rework_signal_minutes,
                bool_or(limited_presence) AS limited_presence,
                bool_or(change_counts_unavailable) AS change_counts_unavailable
         FROM project_minutes GROUP BY project_id",
    )
    .bind(user_id)
    .bind(allowed)
    .bind(latest + MINUTE_MS as i64 - LOOKBACK_MS)
    .bind(latest + MINUTE_MS as i64)
    .bind(i64::from(VERIFICATION_LOOP_FRICTION_MILLI))
    .bind(&ruleset_ids)
    .bind(&rework_values)
    .bind(&from_ids)
    .bind(&root_ids)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.project_id, row.craft))
        .collect())
}
