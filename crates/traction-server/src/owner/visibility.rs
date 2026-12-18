//! Sharing settings belong to the signed-in account and its original Projects.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{session, write_session};
use crate::aliases;
use crate::app::AppState;
use crate::error::ApiError;
use crate::store::read_snapshot;
use crate::visibility::{project_sharing, shared_groups};

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/owner/visibility", get(settings).post(set_profile))
        .route("/api/owner/visibility/projects/{id}", post(set_project))
}

#[derive(Serialize)]
struct Settings {
    handle: String,
    profile_public: bool,
    projects: Vec<ProjectSetting>,
    csrf_token: String,
}

#[derive(Serialize)]
struct ProjectSetting {
    project_id: String,
    project_name: String,
    share_on_profile: bool,
    has_public_repo: bool,
    published: bool,
}

async fn settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Settings>, ApiError> {
    let owner = session(&state, &headers).await?;
    let mut tx = read_snapshot(&state.pool).await?;
    let (handle, profile_public): (String, bool) =
        sqlx::query_as("SELECT public_handle, profile_public FROM users WHERE id = $1")
            .bind(&owner.user_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(ApiError::unauthorized)?;
    let aliases = aliases::load(&mut *tx, &owner.user_id).await?;
    let rows = project_sharing(&state, &mut tx, &owner.user_id).await?;
    let groups = shared_groups(&rows, &aliases);
    tx.commit().await?;
    let projects = rows
        .into_iter()
        .map(|row| ProjectSetting {
            has_public_repo: row.has_public_repo(),
            published: profile_public && groups.contains_key(&aliases.resolve(&row.project_id)),
            project_id: row.project_id,
            project_name: row.project_name,
            share_on_profile: row.share_on_profile,
        })
        .collect();
    Ok(Json(Settings {
        handle,
        profile_public,
        projects,
        csrf_token: owner.csrf_token,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfilePreference {
    profile_public: bool,
}

async fn set_profile(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<ProfilePreference>,
) -> Result<StatusCode, ApiError> {
    let owner = write_session(&state, &headers).await?;
    sqlx::query("UPDATE users SET profile_public = $2 WHERE id = $1")
        .bind(&owner.user_id)
        .bind(request.profile_public)
        .execute(&state.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectPreference {
    share_on_profile: bool,
}

async fn set_project(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<ProjectPreference>,
) -> Result<StatusCode, ApiError> {
    let owner = write_session(&state, &headers).await?;
    let result = sqlx::query(
        "UPDATE projects SET share_on_profile = $3 WHERE user_id = $1 AND project_id = $2",
    )
    .bind(&owner.user_id)
    .bind(id)
    .bind(request.share_on_profile)
    .execute(&state.pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found"));
    }
    Ok(StatusCode::NO_CONTENT)
}
