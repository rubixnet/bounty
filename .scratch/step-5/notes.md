# Step 5 — Decisions locked before the spec (grill, 2026-11-27)

Step 5 is paused until 3b and 3c pass their Exit Gate items. Resume with `/to-spec` using these answers.

Prerequisite findings at grill time: 3b/3c (frames, vault, `/submit`, Redaction, `.traction-bundle`), 1d (OpenCode plugin, Codex tailer) and 1e (tray, auto-start, RSS/CPU) were unbuilt. No AST/diff-size signal, no stored repo visibility, no `% redacted` check, no Impossible Offline Cloud Session flag.

1. **Order:** `3b → 3c → 5a → 1d → 5b → 5c`; `1e` before Step 6. Attack 1 stays an OpenCode prompt loop (no deviation).
2. **Spec shape:** one `.scratch/step-5/spec.md` in tracer-bullet slices `5a` (audit pipeline + eligibility), `5b` (reviewer view), `5c` (red team).
3. **Eligibility (ADR 0002):** refuse at `POST /v1/bundles` with value-free reason codes `not_linked` / `repo_not_public`; re-check against GitHub at `complete`; never a triage colour (ineligible ≠ fraud). Repo turning private after submission → reviewer-visible flag `repo_visibility_changed`, no auto-revoke. Store `repo_private` + `checked_at` on the link, refreshed on `sync`.
4. **Zero-Change Stretch** replaces "zero-AST-delta stretches": a run of ≥N minutes of Logged Human/Agent time with no signed change evidence, computed from signed Work Bucket fields only (never Timeline Marks, ADR 0005). Record as a deviation in `docs/steps.md`. If no signed bucket field carries change evidence, a slice adds one.
5. **Impossible Offline Cloud Session:** `offline_buffered` minute with Agent Compute from a `cloud_api` Harness → Yellow + Anomaly Pin, never Red on its own; share threshold in server config. Local-model and manual offline time stay clean.
6. **Reviewer UI:** static HTML/JS/CSS served by `traction-server` under `/review/…`, no build step, no npm deps, gated by the `reviewer` role session. Step 6 may restyle via the design seam.
7. **Verdicts:** append-only log per submission: `approve`, `deflate` (`approved_sec < submitted_sec`), `flag`; closed-enum reason codes + optional reviewer note that is never exported. Latest verdict wins; no self-review; verdicts never change buckets.
8. **`ProjectDbExporter`:** trait + structured JSON audit exporter (hours, verdict, reason codes, repo URL, verification result; no paths/usernames) + config-gated Hack Club Unified Projects DB (Airtable) stub using the real schema field names (research them; don't ask the human).
9. **Timed walkthrough:** agent builds seeded multi-hour fixtures (real struggle vs scripted loop) and a walkthrough script; the human runs it timed, result recorded in `docs/`. Plus an automated proxy test: the scripted-loop Project's top Anomaly Pin is visible on first load with no interaction.
10. **`traction doctor` / `traction uninstall`:** optional `5d` after 5c sign-off, outside the Step 5 gate.
