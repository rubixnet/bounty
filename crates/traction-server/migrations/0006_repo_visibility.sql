-- Submission Eligibility (ADR 0002, Step 5a): a Project may be submitted only
-- when its Linked Repo is public. The link and every sync store what GitHub
-- said and when; `POST /v1/bundles` refuses on it. `checked_at_ms = 0` (rows
-- that predate this migration) is always stale, so the first submission
-- re-checks live.
ALTER TABLE linked_repos
    ADD COLUMN repo_private  BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN checked_at_ms BIGINT  NOT NULL DEFAULT 0;
