# 02 — Bound the post-Anchor tail

**What to build:** Give an owner a recoverable response when a valid submission contains too many windows sealed after its device's newest matching Anchor.

**Blocked by:** 01 — [Guard Verdict deletion](01-verdict-delete.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#submission-hardening). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Enforce a configurable server policy defaulting to five. Count Sealed Windows across Projects, keys and Successor Chains. Check sparse windows, a key change, a non-default cap, and 0, 1, 5 and 6 windows at the default.
- [ ] Zero adds no tail reason. The allowed nonempty tail contributes Yellow and the reviewer pin. A valid over-limit tail returns 409 `unanchored_tail_too_large` from completion, with no submitted state, Triage, audit, or Jev charge. Repeated completion attempts are consistent.
- [ ] Update the 40-minute 4g regression. Retain verification-failure precedence for missing, mismatched or absent Anchors and altered signed rows.
- [ ] Through CLI and local Review & Redact, explain sync, review a fresh export, and resubmit. Exercise the path with real offline local-model work and preserve previous redactions.
