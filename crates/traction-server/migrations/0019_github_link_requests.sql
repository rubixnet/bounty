-- One outstanding GitHub authorization per owner session. Starting over
-- supersedes the previous request. Logout and session rotation remove it.
CREATE TABLE github_link_requests (
    session_hash BYTEA PRIMARY KEY REFERENCES owner_sessions (token_hash) ON DELETE CASCADE,
    state_hash BYTEA NOT NULL,
    verifier TEXT NOT NULL,
    project_id TEXT NOT NULL,
    repo TEXT NOT NULL,
    expires_at_ms BIGINT NOT NULL
);
