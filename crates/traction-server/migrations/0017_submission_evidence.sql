-- Older indexes did not record the accepted archive digest or prove exclusive
-- Project scope. Withhold them rather than trusting a mutable legacy object.
DELETE FROM submission_frames;

ALTER TABLE bundles
    ADD COLUMN accepted_blob_sha256 BYTEA CHECK (octet_length(accepted_blob_sha256) = 32),
    ADD COLUMN repo_identity JSONB;

ALTER TABLE submission_audits
    ADD COLUMN timeline JSONB;
