-- The first pin owns the key. Drop competing pins and any undelivered
-- approvals for them, while retaining the devices and their telemetry.
LOCK TABLE pairings IN EXCLUSIVE MODE;
LOCK TABLE device_keys IN SHARE ROW EXCLUSIVE MODE;

WITH ranked AS (
    SELECT device_id, key_id, row_number() OVER (
        PARTITION BY public_key ORDER BY pinned_at, device_id, key_id
    ) AS pin_order
    FROM device_keys
), removed AS (
    DELETE FROM device_keys k USING ranked r
    WHERE k.device_id = r.device_id AND k.key_id = r.key_id AND r.pin_order > 1
    RETURNING k.device_id, k.public_key
)
DELETE FROM pairings p USING removed r
WHERE p.approved_device_id = r.device_id AND p.public_key = r.public_key AND NOT p.token_delivered;

ALTER TABLE device_keys
    ADD CONSTRAINT device_keys_public_key_canonical CHECK (public_key COLLATE "C" ~ '^[0-9a-f]{64}$'),
    ADD CONSTRAINT device_keys_public_key_unique UNIQUE (public_key);
