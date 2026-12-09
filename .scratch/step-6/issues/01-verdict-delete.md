# 01 — Guard Verdict deletion

**What to build:** Make the Verdict log append-only under direct SQL while retaining both account-erasure paths.

**Blocked by:** Step 5 Gate 2 — human logs the passing timed walkthrough and signs off.

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#submission-hardening). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Add the database deletion guard to existing and new Verdict rows. Direct deletion of one or multiple rows with both parents present fails atomically. UPDATE and TRUNCATE still fail.
- [ ] Use real Postgres and the existing account-deletion route. Deleting a submitter removes Verdicts on their bundles and preserves unrelated accounts' history.
- [ ] Delete a reviewer who authored a Verdict on another user's surviving bundle. Only the deleted reviewer's Verdicts on that bundle disappear. Verify the surviving history and latest Verdict.
- [ ] Verify that the guard relies on actual loss of a referenced parent and works with the existing deployment role and migrations.
