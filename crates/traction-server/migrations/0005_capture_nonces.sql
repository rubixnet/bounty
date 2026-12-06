-- Step 3b, slice S2: the Capture Nonce (spec Q9a, choice E). The server
-- issues each device a secret, rotated daily, from which the daemon derives
-- its scheduled capture times; the submission check recomputes them. Every
-- nonce ever issued is kept, so a Frame can be checked against the nonce its
-- `nonce_id` names long after rotation.
--
-- Owner-only: the secret is a verification key, never served by any API, so
-- nothing but the server's own role may read it. It goes with its device
-- (`DELETE /v1/me` cascades through the user) and is also deleted by name.
CREATE TABLE capture_nonces (
    id            TEXT   PRIMARY KEY,
    device_id     TEXT   NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    nonce         BYTEA  NOT NULL CHECK (octet_length(nonce) = 32),
    issued_at_ms  BIGINT NOT NULL
);
CREATE INDEX capture_nonces_current ON capture_nonces (device_id, issued_at_ms DESC);
REVOKE ALL ON capture_nonces FROM PUBLIC;
