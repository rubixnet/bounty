-- The engine's Green/Yellow/Red is a Triage colour; "Verdict" now means only
-- the human reviewer's decision (GLOSSARY).
ALTER TABLE triage_decisions RENAME COLUMN verdict TO colour;

-- Reviewer UI browser sessions (spec 5b-1): only the SHA-256 of the cookie
-- value is stored, so a database leak reveals no usable session.
CREATE TABLE review_sessions (
    token_hash    BYTEA  PRIMARY KEY,
    user_id       TEXT   NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at_ms BIGINT NOT NULL,
    expires_at_ms BIGINT NOT NULL
);
CREATE INDEX review_sessions_expiry ON review_sessions (expires_at_ms);
