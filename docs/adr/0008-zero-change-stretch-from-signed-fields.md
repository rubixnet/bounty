# Zero-Change Stretch is computed from signed fields only

Step 5 asked for "zero-AST-delta stretches". Traction has no AST or diff-size signal, and the Zero Raw Content invariant forbids growing one, so the audit pipeline needs a different stretch signal. The existing `long_run_without_marks` rule read unsigned Timeline Marks over 15-minute slots, which ADR 0005 forbids ("marks never decide anything").

We considered three options and chose the second:

- **(a) Keep `long_run_without_marks`.** Rejected: a forged or dropped mark would move the colour, against ADR 0005.
- **(b) Add signed change evidence and compute from it (chosen).** `traction-rules/2` adds two counters to the signed Work Bucket: `file_mutations` (every `FILE_MUTATION` in the minute, whatever its attribution) and `agent_cloud_sec` (the part of `agent_compute_sec` from `cloud_api` Harnesses). A Zero-Change Stretch is a maximal run of consecutive Project minutes with `human_active_sec + agent_compute_sec > 0` and `file_mutations + commits_human + commits_agent == 0`, of at least `[heuristic] zero_change_stretch_minutes`. Counts only, no free-text slot.
- **(c) Add a diff-size or AST signal.** Rejected: it would need file content, which never enters a `TractionEvent`, SQLite or a payload.

## Consequences

- `long_run_without_marks` is retired and `HeuristicEngine` moves to `heuristic/2`. Marks may still inform a human on the Audit Strip; they feed no rule.
- **Coexistence with `traction-rules/1`.** Every sealed row keeps verifying under the Ruleset ID it was sealed with: the new fields are skipped on serialization when absent, so `traction-rules/1` digests are byte-identical. On a rules/1 row the fields read as absent, meaning "no evidence", never zero: such a minute breaks a stretch and is never the source of a pin. Mixed chains verify.
- **False positives are expected and accepted.** File mutations include Manual Work and Harness edits alike, so a stretch spent only reading and running tests shows up. It is Yellow and a pin, never Red, and the default threshold (30 minutes) is generous and tunable by Fraud Squad in server config, never in the core Ruleset.
- **Scope deviation.** Recorded at the top of Step 5 in `docs/steps.md`. Because this is the Zero-Change Stretch replacing "zero-AST-delta", the "AST Velocity" flamegraph track becomes Change Velocity (counts per minute) in 5b.
