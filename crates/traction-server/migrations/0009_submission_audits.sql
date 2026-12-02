-- Step 5a: the audit report stored beside a submission's Triage decision, one
-- row per bundle. `pins` is a ranked JSON array of Anomaly Pins (closed-enum
-- kind, time range, severity, reason code, counts; no free text). `flags`
-- holds reviewer flags such as `repo_visibility_changed` (ticket 02). Neither
-- is ever shown to the owner.
CREATE TABLE submission_audits (
    bundle_id     TEXT PRIMARY KEY REFERENCES bundles (id) ON DELETE CASCADE,
    pins          JSONB  NOT NULL DEFAULT '[]'::jsonb,
    flags         JSONB  NOT NULL DEFAULT '{}'::jsonb,
    created_at_ms BIGINT NOT NULL
);
