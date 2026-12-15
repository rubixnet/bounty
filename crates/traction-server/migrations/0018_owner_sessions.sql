-- Browser sessions for account owners. The token is kept only as its hash.
CREATE TABLE owner_sessions (
    token_hash    BYTEA PRIMARY KEY,
    user_id       TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at_ms BIGINT NOT NULL
);
CREATE INDEX owner_sessions_expiry ON owner_sessions (expires_at_ms);
CREATE INDEX owner_sessions_user ON owner_sessions (user_id);
