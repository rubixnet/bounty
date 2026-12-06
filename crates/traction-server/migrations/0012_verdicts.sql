-- Step 5b: the Verdict log. Append-only: one row per Verdict, the highest
-- `id` of a submission is its current Verdict and the rest are its history.
-- No route updates or deletes a row, and a trigger refuses UPDATE as well.
-- `note` is the reviewer's optional note, stored for the Fraud Squad and
-- never exported. A Verdict touches no Work Bucket, Anchor or Triage row.
CREATE TABLE verdicts (
    id               BIGSERIAL PRIMARY KEY,
    bundle_id        TEXT   NOT NULL REFERENCES bundles (id) ON DELETE CASCADE,
    reviewer_user_id TEXT   NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind             TEXT   NOT NULL CHECK (kind IN ('approve', 'deflate', 'flag')),
    reasons          TEXT[] NOT NULL
        CHECK (cardinality(reasons) >= 1 AND reasons <@ ARRAY[
            'verified_clean', 'zero_change_stretch', 'impossible_offline_cloud_session',
            'synthetic_input', 'chain_failure', 'repo_visibility_changed',
            'visual_proof_failure', 'other_reviewed']),
    approved_sec     BIGINT CHECK (approved_sec >= 0),
    note             TEXT,
    created_at_ms    BIGINT NOT NULL,
    CHECK ((kind = 'deflate') = (approved_sec IS NOT NULL))
);
CREATE INDEX verdicts_bundle ON verdicts (bundle_id, id DESC);

CREATE FUNCTION verdicts_are_append_only() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'verdicts are append-only';
END;
$$ LANGUAGE plpgsql;
CREATE TRIGGER verdicts_no_update BEFORE UPDATE ON verdicts
    FOR EACH ROW EXECUTE FUNCTION verdicts_are_append_only();
