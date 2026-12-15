//! Owner-only Project connections. Only the opaque state travels through
//! GitHub. The Project, repo and PKCE verifier stay with the owner session.
use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{now_ms, session, write_session};
use crate::aliases::{self, MergeRequest};
use crate::app::AppState;
use crate::error::ApiError;
use crate::github_api::{self, LinkRequest};
use crate::merge::project_totals;
use crate::oidc::pkce_challenge;
use crate::token::{hash_secret, random_hex};

const CALLBACK: &str = "/auth/github/callback";
const LINK_TTL_MS: i64 = 10 * 60 * 1000;

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/owner/projects", get(projects))
        .route("/api/owner/projects/merge", post(merge))
        .route("/api/owner/github/link", post(begin))
        .route(CALLBACK, get(callback))
}

async fn projects(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let owner = session(&state, &headers).await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT project_id, project_name, root_path FROM projects
         WHERE user_id = $1 ORDER BY project_name, project_id",
    )
    .bind(&owner.user_id)
    .fetch_all(&state.pool)
    .await?;
    let aliases = aliases::load(&state.pool, &owner.user_id).await?;
    let totals = project_totals(&state.pool, &owner.user_id).await?;
    // A link can be attached to a merged-away folder. Keep every link
    // visible without moving it or changing submission repo selection.
    let links: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT project_id, full_name, repo_private FROM linked_repos
         WHERE user_id = $1 ORDER BY full_name, project_id",
    )
    .bind(&owner.user_id)
    .fetch_all(&state.pool)
    .await?;
    let mut repos = HashMap::<String, Vec<Value>>::new();
    for (id, name, private) in links {
        repos.entry(aliases.resolve(&id)).or_default().push(json!({
            "name": name, "private": private,
        }));
    }
    let projects: Vec<_> = rows
        .into_iter()
        .filter(|(id, _, _)| !aliases.is_alias(id))
        .map(|(id, name, root)| {
            json!({
                "project_id": id,
                "project_name": name,
                "root_path": root,
                "human_active_sec": totals.get(&id).map_or(0, |t| t.human_active_sec),
                "repos": repos.remove(&id).unwrap_or_default(),
            })
        })
        .collect();
    Ok(Json(
        json!({"projects": projects, "csrf_token": owner.csrf_token}),
    ))
}

async fn merge(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<MergeRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let owner = write_session(&state, &headers).await?;
    aliases::merge_projects(&state, &owner.user_id, request).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    project_id: String,
    repo: String,
}

fn redirect_uri(state: &AppState) -> String {
    format!(
        "{}{CALLBACK}",
        state.config.server.public_url.trim_end_matches('/')
    )
}

async fn begin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(selection): Json<Selection>,
) -> Result<Json<Value>, ApiError> {
    let owner = write_session(&state, &headers).await?;
    github_api::check_project(
        &state,
        &owner.user_id,
        &selection.project_id,
        &selection.repo,
    )
    .await?;
    let config = &state.config.github;
    let base = config.oauth_base_url.trim_end_matches('/');
    let unavailable = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "github_not_configured");
    if config.client_id.is_empty()
        || config.app_id.is_empty()
        || !traction_core::secure_http_url(base)
    {
        return Err(unavailable());
    }
    let mut authorize =
        url::Url::parse(&format!("{base}/login/oauth/authorize")).map_err(|_| unavailable())?;
    let nonce = random_hex(32);
    let verifier = random_hex(32);
    authorize
        .query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", &redirect_uri(&state))
        .append_pair("state", &nonce)
        .append_pair("code_challenge", &pkce_challenge(&verifier))
        .append_pair("code_challenge_method", "S256");
    sqlx::query(
        "INSERT INTO github_link_requests (session_hash, state_hash, verifier, project_id, repo, expires_at_ms)
         VALUES ($1,$2,$3,$4,$5,$6)
         ON CONFLICT (session_hash) DO UPDATE SET
            state_hash = EXCLUDED.state_hash, verifier = EXCLUDED.verifier,
            project_id = EXCLUDED.project_id, repo = EXCLUDED.repo, expires_at_ms = EXCLUDED.expires_at_ms",
    )
    .bind(owner.token_hash.as_slice())
    .bind(hash_secret(&nonce).as_slice())
    .bind(verifier)
    .bind(selection.project_id)
    .bind(selection.repo)
    .bind(now_ms(&state).saturating_add(LINK_TTL_MS))
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({"authorize_url": authorize.as_str()})))
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    query: Result<Query<Callback>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let result = match query {
        Ok(Query(query)) => finish(&state, &headers, query).await,
        Err(_) => Err(ApiError::bad_request("invalid_state")),
    };
    let destination = match result {
        Ok(status) => status,
        Err(e) => match e.code {
            "invalid_state" => "expired",
            "no_push_access" | "app_not_installed" | "github_not_found" => "access",
            _ => "failed",
        },
    };
    // Never relay a code, state or provider error to Next.js.
    (
        [(header::REFERRER_POLICY, "no-referrer")],
        Redirect::to(&format!("/connections?result={destination}")),
    )
        .into_response()
}

async fn finish(
    state: &AppState,
    headers: &HeaderMap,
    query: Callback,
) -> Result<&'static str, ApiError> {
    let owner = session(state, headers).await?;
    // The session FK binds the request to this owner. Consume atomically
    // before any network I/O, including on cancellation or exchange failure.
    let (project_id, repo, verifier): (String, String, String) = sqlx::query_as(
        "DELETE FROM github_link_requests
         WHERE session_hash = $1 AND state_hash = $2 AND expires_at_ms > $3
         RETURNING project_id, repo, verifier",
    )
    .bind(owner.token_hash.as_slice())
    .bind(hash_secret(&query.state).as_slice())
    .bind(now_ms(state))
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| ApiError::bad_request("invalid_state"))?;
    if let Some(error) = query.error {
        return Ok(if error == "access_denied" {
            "cancelled"
        } else {
            "failed"
        });
    }
    let code = query
        .code
        .filter(|code| !code.is_empty())
        .ok_or_else(|| ApiError::bad_request("missing_code"))?;
    let client = github_api::client(state)?;
    let config = state.config.github.clone();
    let redirect = redirect_uri(state);
    let user_token =
        github_api::blocking(move || client.exchange_code(&config, &redirect, &code, &verifier))
            .await?;
    let linked = github_api::link_project(
        state,
        &owner.user_id,
        LinkRequest {
            project_id,
            repo,
            user_token,
        },
    )
    .await?;
    Ok(if linked.commits.is_ok() {
        "linked"
    } else {
        "pending"
    })
}
