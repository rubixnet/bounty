ALTER TABLE users
    ADD COLUMN public_handle TEXT NOT NULL UNIQUE DEFAULT
        ('builder-' || replace(gen_random_uuid()::text, '-', ''))
        CHECK (public_handle ~ '^builder-[0-9a-f]{32}$'),
    ADD COLUMN profile_public BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE projects
    ADD COLUMN share_on_profile BOOLEAN NOT NULL DEFAULT TRUE;

-- A privacy check applies to the GitHub repository even if multiple Projects
-- or owners link it, or the link that recorded the check is later removed.
-- Submission Eligibility continues to use the checks on individual links.
CREATE TABLE repo_sharing_checks (
    github_repo_id BIGINT PRIMARY KEY,
    repo_private BOOLEAN NOT NULL,
    checked_at_ms BIGINT NOT NULL
);

INSERT INTO repo_sharing_checks (github_repo_id, repo_private, checked_at_ms)
SELECT DISTINCT ON (github_repo_id) github_repo_id, repo_private, checked_at_ms
FROM linked_repos WHERE checked_at_ms > 0
ORDER BY github_repo_id, checked_at_ms DESC, repo_private DESC;
