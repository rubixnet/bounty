//! GitHub linking endpoints (spec S3b, Q16). Linking is optional for
//! tracking (ADR 0002); Submission Eligibility is enforced in 5a, not here.
//!
//! - `POST /v1/github/link`: needs a **user-to-server token** that shows push
//!   access on the repo, and the App installed on it. The token is used for
//!   the request and never stored.
//! - `POST /v1/github/projects/{project_id}/sync`: fetches new commits with
//!   an installation token.
//! - `DELETE /v1/github/projects/{project_id}`: unlinks and forgets the
//!   fetched commits.
//!
//! Stored: `oid`, `authored_at`, `committed_at` and the author-match flag in
//! `project_commits`. No messages, no diffs.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{AppState, authenticate};
use crate::error::ApiError;
use crate::github::{CommitRecord, GithubClient, GithubError, RepoAccess, valid_repo_name};

/// A re-fetch asks for commits since the last fetch minus this overlap.
const REFETCH_OVERLAP_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkRequest {
    pub project_id: String,
    /// `owner/name`.
    pub repo: String,
    /// A user-to-server token from the App's OAuth flow.
    pub user_token: String,
}

fn raw_client(state: &AppState) -> Result<Arc<GithubClient>, GithubError> {
    GithubClient::from_config(&state.config.github, |name| std::env::var(name).ok()).map(Arc::new)
}

pub(crate) fn client(state: &AppState) -> Result<Arc<GithubClient>, ApiError> {
    raw_client(state).map_err(map_error)
}

fn map_error(error: GithubError) -> ApiError {
    match error {
        GithubError::RateLimited { retry_after_sec } => ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "github_rate_limited",
            retry_after_sec: Some(retry_after_sec),
        },
        GithubError::NotConfigured => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "github_not_configured")
        }
        GithubError::Unauthorized => ApiError::new(StatusCode::UNAUTHORIZED, "github_unauthorized"),
        GithubError::NotFound => ApiError::new(StatusCode::NOT_FOUND, "github_not_found"),
        GithubError::Http(_) | GithubError::Malformed => {
            ApiError::new(StatusCode::BAD_GATEWAY, "github_unavailable")
        }
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, GithubError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?
        .map_err(map_error)
}

async fn owns_project(
    state: &AppState,
    user_id: &str,
    project_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE user_id = $1 AND project_id = $2)",
    )
    .bind(user_id)
    .bind(project_id)
    .fetch_one(&state.pool)
    .await
}

/// Stores `commits` (idempotent) and stamps the fetch time. Returns the
/// number of commits written.
async fn store_commits(
    state: &AppState,
    user_id: &str,
    repo: &SubmissionRepo,
    github_login: &str,
    commits: &[CommitRecord],
) -> Result<usize, sqlx::Error> {
    let mut tx = state.pool.begin().await?;
    let current: Option<i64> = sqlx::query_scalar(
        "SELECT github_repo_id FROM linked_repos WHERE user_id = $1 AND project_id = $2 FOR UPDATE",
    )
    .bind(user_id)
    .bind(&repo.project_id)
    .fetch_optional(&mut *tx)
    .await?;
    if current != Some(repo.id) {
        return Ok(0);
    }
    for c in commits {
        let matches = c
            .author_login
            .as_deref()
            .is_some_and(|login| login.eq_ignore_ascii_case(github_login));
        sqlx::query(
            "INSERT INTO project_commits
                 (user_id, project_id, oid, authored_at_ms, committed_at_ms, author_match)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (user_id, project_id, oid) DO UPDATE SET
                 authored_at_ms = EXCLUDED.authored_at_ms,
                 committed_at_ms = EXCLUDED.committed_at_ms,
                 author_match = EXCLUDED.author_match",
        )
        .bind(user_id)
        .bind(&repo.project_id)
        .bind(&c.oid)
        .bind(c.authored_at_ms)
        .bind(c.committed_at_ms)
        .bind(matches)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE linked_repos SET last_fetch_ms = $3 WHERE user_id = $1 AND project_id = $2",
    )
    .bind(user_id)
    .bind(&repo.project_id)
    .bind(i64::try_from(state.now_ms()).unwrap_or(i64::MAX))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(commits.len())
}

/// Identifies the exact repository admitted at completion, including alias links.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SubmissionRepo {
    pub id: i64,
    pub full_name: String,
    pub installation_id: i64,
    pub project_id: String,
}

impl SubmissionRepo {
    async fn access(&self, state: &AppState) -> Result<RepoAccess, GithubError> {
        let client = raw_client(state)?;
        let repo = self.clone();
        let now = state.now_ms() / 1000;
        tokio::task::spawn_blocking(move || {
            let token = client.installation_token(repo.installation_id, now)?;
            let access = client.repo_access(&token, &repo.full_name, now)?;
            if access.id != repo.id || !valid_repo_name(&access.full_name) {
                return Err(GithubError::NotFound);
            }
            Ok(access)
        })
        .await
        .map_err(|_| GithubError::Malformed)?
    }

    pub async fn public_url(&self, state: &AppState) -> Option<String> {
        let access = self.access(state).await.ok()?;
        (!access.private).then(|| format!("https://github.com/{}", access.full_name))
    }
}

/// Refreshes the link only while it still names the checked repo, and flags
/// submissions of that repo regardless of later relinks or alias changes.
async fn store_visibility(
    state: &AppState,
    user_id: &str,
    repo: &SubmissionRepo,
    private: bool,
    checked_at_ms: i64,
) -> Result<(), sqlx::Error> {
    let now_ms = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE linked_repos SET repo_private = $4, checked_at_ms = $5
         WHERE user_id = $1 AND project_id = $2 AND github_repo_id = $3",
    )
    .bind(user_id)
    .bind(&repo.project_id)
    .bind(repo.id)
    .bind(private)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    record_sharing_check(&mut tx, repo.id, private, checked_at_ms).await?;
    if private {
        sqlx::query(
            "WITH stamped AS (
                 UPDATE bundles SET repo_visibility_changed_at_ms = $3
                 WHERE user_id = $1 AND repo_identity->>'id' = $2 AND status = 'submitted'
                   AND repo_visibility_changed_at_ms IS NULL
                 RETURNING id
             )
             UPDATE submission_audits
             SET flags = jsonb_set(flags, '{repo_visibility_changed}', 'true')
             WHERE bundle_id IN (SELECT id FROM stamped)",
        )
        .bind(user_id)
        .bind(repo.id.to_string())
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

async fn record_sharing_check(
    conn: &mut sqlx::PgConnection,
    id: i64,
    private: bool,
    checked_at_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO repo_sharing_checks (github_repo_id, repo_private, checked_at_ms)
         VALUES ($1, $2, $3)
         ON CONFLICT (github_repo_id) DO UPDATE SET
             repo_private = EXCLUDED.repo_private, checked_at_ms = EXCLUDED.checked_at_ms
         WHERE EXCLUDED.checked_at_ms > repo_sharing_checks.checked_at_ms
            OR (EXCLUDED.checked_at_ms = repo_sharing_checks.checked_at_ms AND EXCLUDED.repo_private)",
    )
    .bind(id)
    .bind(private)
    .bind(checked_at_ms)
    .execute(conn)
    .await?;
    Ok(())
}

/// Submission Eligibility at upload start (ADR 0002): the Project (or the
/// Project it is merged into, or one merged into it) must have a Linked Repo
/// that is public. Refuses with a value-free `422` code (`not_linked`,
/// `repo_not_public`). A stored check older than `[github] check_staleness_sec`
/// is redone live with the installation token and stored; if that live check
/// fails, the start fails closed (never passes silently).
pub async fn ensure_submittable(
    state: &AppState,
    user_id: &str,
    project_id: &str,
) -> Result<(), ApiError> {
    check_eligibility(state, user_id, project_id, false, map_error)
        .await
        .map(|_| ())
}

/// Submission Eligibility at `complete`: always asks GitHub (the stored check
/// is never trusted here), stores the answer, and refuses `repo_not_public`
/// when private. A failed check is `github_unavailable` with `Retry-After`
/// (never a silent pass, and the caller keeps the bundle `pending`).
pub(crate) async fn ensure_submittable_live(
    state: &AppState,
    user_id: &str,
    project_id: &str,
) -> Result<SubmissionRepo, ApiError> {
    check_eligibility(state, user_id, project_id, true, retryable_unavailable).await
}

/// How long a client is told to wait after a failed live check that carries
/// no hint of its own.
const UNAVAILABLE_RETRY_SEC: u64 = 30;

fn retryable_unavailable(error: GithubError) -> ApiError {
    let retry_after = match error {
        GithubError::RateLimited { retry_after_sec } => retry_after_sec.max(1),
        _ => UNAVAILABLE_RETRY_SEC,
    };
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "github_unavailable",
        retry_after_sec: Some(retry_after),
    }
}

async fn check_eligibility(
    state: &AppState,
    user_id: &str,
    project_id: &str,
    always_live: bool,
    on_error: fn(GithubError) -> ApiError,
) -> Result<SubmissionRepo, ApiError> {
    let aliases = crate::aliases::load(&state.pool, user_id).await?;
    let target = aliases.resolve(project_id);
    let mut group = aliases.members_of(&target);
    group.push(target);
    group.push(project_id.to_owned());
    let row: Option<(String, i64, String, i64, bool, i64)> = sqlx::query_as(
        "SELECT project_id, github_repo_id, full_name, installation_id, repo_private, checked_at_ms
         FROM linked_repos
         WHERE user_id = $1 AND project_id = ANY($2)
         ORDER BY (project_id = $3) DESC, linked_at_ms DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(&group)
    .bind(project_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((project_id, id, full_name, installation_id, mut private, checked_at)) = row else {
        return Err(ApiError::unprocessable("not_linked"));
    };
    let mut repo = SubmissionRepo {
        id,
        full_name,
        installation_id,
        project_id,
    };
    let now_ms = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let bound_ms = i64::try_from(state.config.github.check_staleness_sec)
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    if always_live || (!private && now_ms.saturating_sub(checked_at) > bound_ms) {
        let access = repo.access(state).await.map_err(on_error)?;
        private = access.private;
        repo.full_name = access.full_name;
        let checked_at = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
        store_visibility(state, user_id, &repo, private, checked_at).await?;
    }
    if private {
        return Err(ApiError::unprocessable("repo_not_public"));
    }
    Ok(repo)
}

/// Fetches and stores the commits of a linked Project.
async fn fetch_linked(
    state: &AppState,
    client: Arc<GithubClient>,
    user_id: &str,
    project_id: &str,
) -> Result<usize, ApiError> {
    let row: Option<(i64, String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT github_repo_id, full_name, installation_id, last_fetch_ms FROM linked_repos
         WHERE user_id = $1 AND project_id = $2",
    )
    .bind(user_id)
    .bind(project_id)
    .fetch_optional(&state.pool)
    .await?;
    let (repo_id, full_name, installation, last_fetch) =
        row.ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_linked"))?;
    let login: Option<String> =
        sqlx::query_scalar("SELECT login FROM github_accounts WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await?;
    let login = login.unwrap_or_default();
    let since = last_fetch.map(|t| t - REFETCH_OVERLAP_MS);
    let now_sec = state.now_ms() / 1000;
    let repo = full_name.clone();
    // Visibility first, so a rate-limited commit fetch still refreshes it.
    let clock = Arc::clone(&state.clock);
    let (private, checked_at, commits) = blocking(move || {
        let token = client.installation_token(installation, now_sec)?;
        let access = client.repo_access(&token, &repo, now_sec)?;
        if access.id != repo_id {
            return Err(GithubError::NotFound);
        }
        Ok((
            access.private,
            i64::try_from(clock() / 1000).unwrap_or(i64::MAX),
            client.fetch_commits(&token, &repo, since, now_sec),
        ))
    })
    .await?;
    let repo = SubmissionRepo {
        id: repo_id,
        full_name,
        installation_id: installation,
        project_id: project_id.to_owned(),
    };
    store_visibility(state, user_id, &repo, private, checked_at).await?;
    let commits = commits.map_err(map_error)?;
    Ok(store_commits(state, user_id, &repo, &login, &commits).await?)
}

/// `POST /v1/github/link`.
pub async fn link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<LinkRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let linked = link_project(&state, &caller.user_id, request).await?;
    let body = match linked.commits {
        Ok(stored) => json!({ "linked": true, "repo": linked.repo, "commits_stored": stored }),
        Err(e)
            if e.status == StatusCode::SERVICE_UNAVAILABLE && e.code == "github_rate_limited" =>
        {
            json!({ "linked": true, "repo": linked.repo, "commits_pending": true,
                    "retry_after_sec": e.retry_after_sec })
        }
        Err(e) => return Err(e),
    };
    Ok((StatusCode::CREATED, Json(body)))
}

pub(crate) async fn check_project(
    state: &AppState,
    user_id: &str,
    project_id: &str,
    repo: &str,
) -> Result<(), ApiError> {
    if !valid_repo_name(repo) {
        return Err(ApiError::bad_request("bad_repo"));
    }
    if !owns_project(state, user_id, project_id).await? {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found"));
    }
    Ok(())
}

pub(crate) async fn link_project(
    state: &AppState,
    user_id: &str,
    request: LinkRequest,
) -> Result<Linked, ApiError> {
    check_project(state, user_id, &request.project_id, &request.repo).await?;
    let client = client(state)?;
    let now_sec = state.now_ms() / 1000;

    // 1. The user-to-server token must show push access on the repo.
    let (user, access) = {
        let (client, token, repo) = (
            Arc::clone(&client),
            request.user_token,
            request.repo.clone(),
        );
        blocking(move || {
            let user = client.user(&token, now_sec)?;
            let access = client.repo_access(&token, &repo, now_sec)?;
            Ok((user, access))
        })
        .await?
    };
    if !access.full_name.eq_ignore_ascii_case(&request.repo) {
        return Err(map_error(GithubError::Malformed));
    }
    if !access.push {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "no_push_access"));
    }
    let checked_at = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);

    // 2. The App must be installed on the repo (the user picked it there).
    let installation = {
        let (client, repo) = (Arc::clone(&client), access.full_name.clone());
        blocking(move || client.installation_for_repo(&repo, now_sec))
            .await
            .map_err(|e| {
                if e.status == StatusCode::NOT_FOUND {
                    ApiError::new(StatusCode::CONFLICT, "app_not_installed")
                } else {
                    e
                }
            })?
    };

    let now_ms = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO github_accounts (user_id, github_id, login, linked_at_ms)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id) DO UPDATE SET github_id = EXCLUDED.github_id,
                                              login = EXCLUDED.login",
    )
    .bind(user_id)
    .bind(user.id)
    .bind(&user.login)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    let previous: Option<i64> = sqlx::query_scalar(
        "SELECT github_repo_id FROM linked_repos WHERE user_id = $1 AND project_id = $2 FOR UPDATE",
    )
    .bind(user_id)
    .bind(&request.project_id)
    .fetch_optional(&mut *tx)
    .await?;
    if previous.is_some_and(|id| id != access.id) {
        sqlx::query("DELETE FROM project_commits WHERE user_id = $1 AND project_id = $2")
            .bind(user_id)
            .bind(&request.project_id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $6)
         ON CONFLICT (user_id, project_id) DO UPDATE SET
             github_repo_id = EXCLUDED.github_repo_id, full_name = EXCLUDED.full_name,
             installation_id = EXCLUDED.installation_id, last_fetch_ms = NULL,
             repo_private = EXCLUDED.repo_private, checked_at_ms = EXCLUDED.checked_at_ms",
    )
    .bind(user_id)
    .bind(&request.project_id)
    .bind(access.id)
    .bind(&access.full_name)
    .bind(installation)
    .bind(now_ms)
    .bind(access.private)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE projects SET linked_repo = $3 WHERE user_id = $1 AND project_id = $2")
        .bind(user_id)
        .bind(&request.project_id)
        .bind(&access.full_name)
        .execute(&mut *tx)
        .await?;
    record_sharing_check(&mut tx, access.id, access.private, checked_at).await?;
    tx.commit().await?;

    // The link is durable even if the initial commit fetch fails.
    let commits = fetch_linked(state, client, user_id, &request.project_id).await;
    Ok(Linked {
        repo: access.full_name,
        commits,
    })
}

pub(crate) struct Linked {
    repo: String,
    pub commits: Result<usize, ApiError>,
}

/// `POST /v1/github/projects/{project_id}/sync`.
pub async fn sync(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let client = client(&state)?;
    let stored = fetch_linked(&state, client, &caller.user_id, &project_id).await?;
    Ok(Json(json!({ "commits_stored": stored })))
}

/// `DELETE /v1/github/projects/{project_id}`.
pub async fn unlink(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let mut tx = state.pool.begin().await?;
    let removed = sqlx::query("DELETE FROM linked_repos WHERE user_id = $1 AND project_id = $2")
        .bind(&caller.user_id)
        .bind(&project_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed == 0 {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_linked"));
    }
    sqlx::query("UPDATE projects SET linked_repo = NULL WHERE user_id = $1 AND project_id = $2")
        .bind(&caller.user_id)
        .bind(&project_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM project_commits WHERE user_id = $1 AND project_id = $2")
        .bind(&caller.user_id)
        .bind(&project_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
