export type Progress = {
  as_of_day_ms: number | null;
  deep_flow_streak_days: number;
  comfort_zone_growth: {
    baseline_per_mille: number;
    observation_per_mille: number;
  } | null;
};

export function WorkProgress({ progress }: { progress: Progress }) {
  const { as_of_day_ms, deep_flow_streak_days: streak, comfort_zone_growth: growth } = progress;
  const day = as_of_day_ms === null ? null : new Date(as_of_day_ms).toISOString().slice(0, 10);
  const change = growth ? growth.observation_per_mille - growth.baseline_per_mille : 0;
  const streakLabel = streak ? `${streak} ${streak === 1 ? "day" : "days"}` : "No recorded streak.";

  return (
    <div className="mt-6">
      <div className="grid gap-4 sm:grid-cols-2">
        <section aria-labelledby="deep-flow" className="rounded-lg border border-ink bg-panel p-4">
          <h2 id="deep-flow" className="mt-0 mb-2 text-lg font-bold">Deep-flow streak</h2>
          <p className="mt-0 mb-2 font-bold">
            {day === null ? "No synced Human Active Time yet." : streakLabel}
          </p>
          <p className="m-0 text-muted">
            Consecutive UTC days, up to 30, ending on the latest day with synced Human Active Time.
            Each day needs 30 consecutive full Human Active minutes before midnight UTC.
            A partial or missing minute breaks the run. Overlapping buckets count once, and partial buckets
            stay partial.
          </p>
        </section>
        <section aria-labelledby="comfort-growth" className="rounded-lg border border-ink bg-panel p-4">
          <h2 id="comfort-growth" className="mt-0 mb-2 text-lg font-bold">Comfort-zone growth</h2>
          <p className="mt-0 mb-2 font-bold">
            {growth ? `${change > 0 ? "+" : ""}${(change / 10).toFixed(1)} percentage points` : "Insufficient evidence."}
          </p>
          {growth && (
            <p className="mt-0 mb-2">
              {(growth.baseline_per_mille / 10).toFixed(1)}% baseline · {(growth.observation_per_mille / 10).toFixed(1)}% observed
            </p>
          )}
          <p className="m-0 text-muted">
            Share of Human Active minutes with any recorded friction or prompt specificity of at least 300 out of 1,000.
            Each UTC minute counts once. The latest 7 UTC days, including the last day with synced Human
            Active Time, are compared with the preceding 30. Each period needs 30 recorded minutes across
            at least 3 days. This compares recorded signals. The device uses its own comfort-zone baseline for scoring.
          </p>
        </section>
      </div>
      <p className="mt-2 mb-0 text-muted">
        {day && <>Based on work through <time dateTime={day}>{day}</time> UTC. </>}
        Reduced telemetry gives less detail about presence. Gaps in the record can also reflect unsynced work.
      </p>
    </div>
  );
}
