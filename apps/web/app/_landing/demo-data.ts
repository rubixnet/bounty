// One synthetic hour, with no edits or commits between 14:12 and 14:42.
// The last verified minute ends at 14:12. Presence stays fresh for 90 seconds.
export const humanMinutes = 30;
export const agentMinutes = 42;
export const mutations = [
  2, 5, 3, 7, 2, 1, 4, 2, 6, 3, 8, 2,
  ...Array<number>(30).fill(0),
  3, 5, 7, 2, 6, 4, 8, 2, 3, 6, 4, 5, 1, 4, 7, 3, 5, 2,
];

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

export const frameRecord =
  '"record":{"captured_at_ms":1800000000123,' +
  '"frame_hash":"14e0eb9eda7402f94eee31d299ad3d76a6a4920f142f218fc4022749256a1619",' +
  '"frame_id":"1800000000123-00","nonce_id":null,"scheduled_at_ms":1800000000000,"trigger":"scheduled"}';

export const profile = {
  handle: "sample",
  url: "https://traction.example/u/sample",
  logged: `${humanMinutes}m`,
  projects: [{ name: "Orbit", logged: `${humanMinutes}m` }],
};
