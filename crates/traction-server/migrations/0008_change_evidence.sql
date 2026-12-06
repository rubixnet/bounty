-- Step 5a: signed change evidence (`traction-rules/2`). Counts only. NULL on a
-- `traction-rules/1` row means "no evidence", never zero. A partitioned
-- parent's new columns reach every partition. No default: a rules/1 row is
-- stored with both NULL, a rules/2 row with both set.
ALTER TABLE work_buckets ADD COLUMN file_mutations BIGINT
    CHECK (file_mutations IS NULL OR file_mutations >= 0);
ALTER TABLE work_buckets ADD COLUMN agent_cloud_sec BIGINT
    CHECK (agent_cloud_sec IS NULL OR agent_cloud_sec >= 0);
