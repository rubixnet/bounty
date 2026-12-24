// One synthetic hour, with no edits or commits between 14:12 and 14:42.
// The last verified minute ends at 14:12. Presence stays fresh for 90 seconds.
const mutations = [
  2, 5, 3, 7, 2, 1, 4, 2, 6, 3, 8, 2,
  ...Array<number>(30).fill(0),
  3, 5, 7, 2, 6, 4, 8, 2, 3, 6, 4, 5, 1, 4, 7, 3, 5, 2,
];

export const modes = {
  coding: "Code by hand",
  ai_paired: "Pair with AI",
  spoof_alert: "Run Mouse Jiggler",
  idle_autonomous: "Walk away (AI loop)",
} as const;

export type Mode = keyof typeof modes;
type Interval = readonly [start: number, end: number];
type Bin = {
  human: number;
  agent: number;
  unverified: number;
  files: number;
};
type Finding = {
  at: number;
  end: number;
  reason: string;
  detail: string;
};

function session(
  minute: number,
  human: readonly Interval[],
  agent: readonly Interval[],
  unverified: readonly Interval[],
  count: (minute: number, human: number) => number,
  finding?: Finding,
) {
  const seconds = (intervals: readonly Interval[], minute: number) =>
    intervals.reduce((sum, [start, end]) =>
      sum + Math.max(0, Math.min(end, minute + 1) - Math.max(start, minute)) * 60, 0);
  const bins: Bin[] = Array.from({ length: 60 }, (_, i) => {
    const active = seconds(human, i);
    return {
      human: active,
      agent: seconds(agent, i),
      unverified: seconds(unverified, i),
      files: count(i, active),
    };
  });
  const clocks = ["human", "agent", "unverified"] as const;
  const totals = clocks.map(clock => bins.reduce((sum, bin) => sum + bin[clock], 0));
  return { minute, bins, totals, finding };
}

const handCounts = [2, 5, 1, 4, 0, 3, 7, 2];
const jigglerCounts = [3, 0, 2, 4];

export const sessions = {
  coding: session(9, [[0, 25], [30, 55]], [], [],
    (i, human) => human ? handCounts[(i < 25 ? i : i - 5) % handCounts.length] : 0),
  ai_paired: session(9, [[0, 12], [42, 60]], [[6, 48]], [[13.5, 42]], i => mutations[i], {
    at: 12, end: 42,
    reason: "Rank #1 · Activity without file changes",
    detail: "Activity continued for 30 minutes without recorded file changes or commits. Review the gap alongside other evidence.",
  }),
  spoof_alert: session(10, [[0, 10], [50, 60]], [], [],
    (i, human) => human ? jigglerCounts[(i < 10 ? i : i - 40) % jigglerCounts.length] : 0, {
    at: 10, end: 50,
    reason: "Simulated input, no file changes",
    detail: "The middle 40 minutes are excluded. This sample contains simulated input and no Agent Compute Time.",
  }),
  idle_autonomous: session(14, [[0, 12]], [[6, 60]], [[13.5, 60]],
    i => i < 12 ? mutations[i] : i % 5 === 0 ? 2 : 0, {
    at: 13.5, end: 60,
    reason: "Agent continued after presence lapsed",
    detail: "The agent ran through the end of the hour. From 14:13:30 UTC, that activity is unverified.",
  }),
};

export function clockDuration(seconds: number) {
  const minutes = Math.floor(seconds / 60);
  const remainder = seconds % 60;
  return minutes ? `${minutes}m${remainder ? ` ${remainder}s` : ""}` : `${remainder}s`;
}

// Precomputed display fixtures only. Canonicalization and signing stay in traction-core.
// See canonical_json.rs, sync/heartbeat.rs and the first record in frame_vectors.rs.
export const localEvent =
  '{"attribution_source":"harness_hook","cwd":"/abs/path/to/working/dir","end_reason":"completed",' +
  '"event_id":"019a7c2e-8b4d-7000-8000-000000000001","event_type":"TURN_END","harness_id":"claude-code",' +
  '"metrics_only":{"diff_lines_delta":24,"exit_code":1,"has_stacktrace":true,"mutation_kind":null,' +
  '"prompt_char_len":142,"repo_symbol_hits":3,"tool_name":"Bash"},"model_id":"optional-model-string",' +
  '"network_class":"cloud_api","parent_orchestrator_id":null,' +
  '"project_id":"git:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",' +
  '"schema_version":1,"session_id":"string","timestamp_ms":1795432800000}';

export const heartbeatExcerpt =
  '{"projects":[{"os_username":"sample","project_home_relative_path":"projects/Orbit",' +
  '"project_name":"Orbit","project_root_path":"/home/sample/projects/Orbit"}],"sync_mode":"realtime",' +
  '"tip":{"entry_hash":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",' +
  '"key_id":"ed25519:0123456789abcdef0123456789abcdef","seq":41,"window_start_ms":1800000000000},' +
  '"work_buckets":[{"agent_compute_sec":60,"file_mutations":3,"human_active_sec":60,' +
  '"idle_autonomous_sec":0,"minute_start_ms":1800000060000,"ruleset_id":"traction-rules/2"}]}';

const frameRecord =
  '"record":{"captured_at_ms":1800000000123,' +
  '"frame_hash":"14e0eb9eda7402f94eee31d299ad3d76a6a4920f142f218fc4022749256a1619",' +
  '"frame_id":"1800000000123-00","nonce_id":null,"scheduled_at_ms":1800000000000,"trigger":"scheduled"}';

const additionalFrameHashes = [
  "360db7617706793f08ece0b151d88d50d33177b81d320be327553ab2d397a755",
  "f5bb3670f90bb6729ea10475b9fce5ccb0264849d60189d337095052cace453f",
  "07898bc88fabb9d655f37e688040cf73cfb72cc640a7456b119206f76a0c6038",
  "c2bdf0469d3532505207980249ffc74db61c728c3196a49f0ab391b6afe7a423",
  "eafedf44ecfcb529b38e28819e996598099ae817a10c095e954ef22e1c743f44",
];

export const frames = ["08:00", "08:09", "08:20", "08:32", "08:44", "08:57"].map((stamp, i) => {
  const scheduled = 1800000000000 + Number(stamp.slice(3)) * 60_000;
  const captured = scheduled + 123;
  return {
    number: String(i + 1).padStart(2, "0"),
    stamp,
    record: i === 0 ? frameRecord :
      `"record":${JSON.stringify({
        captured_at_ms: captured,
        frame_hash: additionalFrameHashes[i - 1],
        frame_id: `${captured}-00`,
        nonce_id: null,
        scheduled_at_ms: scheduled,
        trigger: "scheduled",
      })}`,
  };
});

const logged = clockDuration(sessions.ai_paired.totals[0]);

export const profile = {
  handle: "sample",
  url: "https://traction.example/u/sample",
  logged,
  projects: [{ name: "Orbit", logged }],
};
