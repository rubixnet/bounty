//! Dashboard progress derived from synced Work Buckets.

use serde::Serialize;
use sqlx::PgConnection;
use traction_core::MINUTE_MS;

const DAY_MS: i64 = 24 * 60 * MINUTE_MS as i64;
const RUN_MINUTES: i64 = 30;
const STREAK_DAYS: i64 = 30;
const OBSERVATION_DAYS: i64 = 7;
const BASELINE_DAYS: i64 = 30;
const MIN_SAMPLE_DAYS: usize = 3;
const MIN_SAMPLE_MINUTES: i64 = 30;
const SPECIFICITY_THRESHOLD: i64 = 300;

#[derive(Default, Serialize)]
pub(crate) struct Progress {
    as_of_day_ms: Option<i64>,
    deep_flow_streak_days: i64,
    comfort_zone_growth: Option<Growth>,
}

#[derive(Serialize)]
struct Growth {
    baseline_per_mille: i64,
    observation_per_mille: i64,
}

#[derive(sqlx::FromRow)]
struct Day {
    day: i64,
    active_minutes: i64,
    signal_minutes: i64,
    deep_flow: bool,
}

fn signal_rate(days: &[Day]) -> Option<i64> {
    let minutes: i64 = days.iter().map(|day| day.active_minutes).sum();
    let signals: i64 = days.iter().map(|day| day.signal_minutes).sum();
    (days.len() >= MIN_SAMPLE_DAYS && minutes >= MIN_SAMPLE_MINUTES)
        .then(|| (signals * 1_000 + minutes / 2) / minutes)
}

/// Read the account as one timeline. The public caller supplies the same
/// original Project IDs it uses for Logged Hours, before choosing any bounds.
pub(crate) async fn progress_in(
    conn: &mut PgConnection,
    user_id: &str,
    allowed: Option<&[String]>,
) -> Result<Progress, sqlx::Error> {
    let latest: Option<i64> = sqlx::query_scalar(
        "SELECT minute_start_ms FROM work_buckets
         WHERE user_id = $1 AND ($2::text[] IS NULL OR project_id = ANY($2))
           AND human_active_sec > 0 AND telemetry_tier <> 'none' AND NOT injected_hid_detected
         ORDER BY minute_start_ms DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(allowed)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(latest) = latest else {
        return Ok(Progress::default());
    };
    let day = latest / DAY_MS;
    // Minute-level data cannot establish that partial seconds on separate
    // devices were disjoint. Require one full bucket for a run minute.
    let days: Vec<Day> = sqlx::query_as(
        "WITH minutes AS (
            SELECT minute_start_ms, minute_start_ms / $5 AS day,
                   bool_or(human_active_sec = 60) AS full_minute,
                   bool_or(axis_friction > 0 OR axis_specificity >= $7) AS has_signal
            FROM work_buckets
            WHERE user_id = $1 AND ($2::text[] IS NULL OR project_id = ANY($2))
              AND minute_start_ms >= $3 AND minute_start_ms < $4
              AND human_active_sec > 0 AND telemetry_tier <> 'none' AND NOT injected_hid_detected
            GROUP BY minute_start_ms
         ), runs AS (
            SELECT day, minute_start_ms - $6 * row_number() OVER (
                PARTITION BY day ORDER BY minute_start_ms
            ) AS run
            FROM minutes WHERE full_minute AND day >= $9
         ), qualifying_days AS (
            SELECT DISTINCT day FROM runs GROUP BY day, run HAVING count(*) >= $8
         )
         SELECT minutes.day, count(*) AS active_minutes,
                count(*) FILTER (WHERE has_signal) AS signal_minutes,
                qualifying_days.day IS NOT NULL AS deep_flow
         FROM minutes LEFT JOIN qualifying_days USING (day)
         GROUP BY minutes.day, qualifying_days.day ORDER BY minutes.day DESC",
    )
    .bind(user_id)
    .bind(allowed)
    .bind((day + 1 - OBSERVATION_DAYS - BASELINE_DAYS) * DAY_MS)
    .bind((day + 1) * DAY_MS)
    .bind(DAY_MS)
    .bind(MINUTE_MS as i64)
    .bind(SPECIFICITY_THRESHOLD)
    .bind(RUN_MINUTES)
    .bind(day + 1 - STREAK_DAYS)
    .fetch_all(conn)
    .await?;
    Ok(summarize(day, &days))
}

fn summarize(latest_day: i64, days: &[Day]) -> Progress {
    let deep_flow_streak_days = days
        .iter()
        .zip((0..STREAK_DAYS).map(|ago| latest_day - ago))
        .take_while(|(day, expected)| day.day == *expected && day.deep_flow)
        .count() as i64;
    let (observation, baseline) =
        days.split_at(days.partition_point(|day| day.day > latest_day - OBSERVATION_DAYS));
    let comfort_zone_growth = signal_rate(observation).zip(signal_rate(baseline)).map(
        |(observation_per_mille, baseline_per_mille)| Growth {
            baseline_per_mille,
            observation_per_mille,
        },
    );
    Progress {
        as_of_day_ms: Some(latest_day * DAY_MS),
        deep_flow_streak_days,
        comfort_zone_growth,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_sample_needs_thirty_minutes_over_three_days() {
        let mut days = [101, 100, 99].map(|day| Day {
            day,
            active_minutes: 15,
            signal_minutes: 0,
            deep_flow: false,
        });
        assert_eq!(signal_rate(&days[..2]), None);
        for day in &mut days {
            day.active_minutes = 10;
        }
        days[2].active_minutes = 9;
        assert_eq!(signal_rate(&days), None);
        days[2].active_minutes = 10;
        assert_eq!(signal_rate(&days), Some(0));
        days[2].signal_minutes = 1;
        assert_eq!(signal_rate(&days), Some(33));
    }
}
