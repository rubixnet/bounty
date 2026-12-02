-- Step 5b: the Frame index of a submission, taken at `complete` from the
-- already verified bundle. It holds no pixels (those stay in the stored
-- blob and are re-verified on read) and no text: an id, the signed hash, the
-- capture time, the closed-enum trigger and the state the bundle declared.
-- `available` Frames ship pixels; `redacted` is a user Redaction;
-- `expired` is Vault retention (counted apart, as Step 3c).
CREATE TABLE submission_frames (
    bundle_id      TEXT   NOT NULL REFERENCES bundles (id) ON DELETE CASCADE,
    frame_id       TEXT   NOT NULL,
    frame_hash     TEXT   NOT NULL,
    captured_at_ms BIGINT NOT NULL,
    trigger        TEXT   NOT NULL,
    state          TEXT   NOT NULL CHECK (state IN ('available', 'redacted', 'expired')),
    PRIMARY KEY (bundle_id, frame_id)
);
CREATE INDEX submission_frames_time ON submission_frames (bundle_id, captured_at_ms, frame_id);
