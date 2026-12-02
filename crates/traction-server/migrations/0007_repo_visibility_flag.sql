-- Reviewer flag (ADR 0002, Step 5a): a `sync` that finds the Linked Repo
-- private after a submission was accepted stamps the submission here. It is a
-- flag only: the Triage colour and reasons are unchanged and nothing is
-- revoked. NULL means no change was seen.
ALTER TABLE bundles ADD COLUMN repo_visibility_changed_at_ms BIGINT;
