//! Shared state, the router and bearer authentication.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use axum::routing::{delete, get, post, put};
use sqlx::PgPool;

use crate::auth::AuthProvider;
use crate::blob::BlobStore;
use crate::config::Config;
use crate::decision::DecisionEngine;
use crate::error::ApiError;
use crate::fanout::LiveFanout;
use crate::partition::Month;
use crate::rate_limit::RateLimiter;
use crate::token::{bearer, hash_secret};
use crate::{
    aliases, anchors, auth, github_api, live, owner, pairing, review, review_api, submission,
    views, visibility,
};

/// Microseconds since the Unix epoch. Injectable so tests control time.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
    })
}

pub struct AppState {
    pub pool: PgPool,
    pub config: Config,
    pub auth: Box<dyn AuthProvider>,
    /// Where Audit Bundles are stored (`[blob]`).
    pub blobs: Arc<dyn BlobStore>,
    /// The engine that triages a submitted bundle; `HeuristicEngine` by default.
    pub engine: Arc<dyn DecisionEngine>,
    /// The Unified Projects DB exporter, when `[export.unified_projects_db]`
    /// is enabled (its token resolved at start).
    pub unified_projects_db: Option<Arc<crate::export::UnifiedProjectsDbExporter>>,
    pub fanout: Arc<dyn LiveFanout>,
    pub limiter: RateLimiter,
    pub clock: Clock,
    /// Months whose partitions this process already created.
    pub known_months: Mutex<HashSet<Month>>,
}

impl AppState {
    pub fn now_ms(&self) -> u64 {
        (self.clock)() / 1000
    }
}

/// An authenticated, non-revoked device.
pub struct Device {
    pub id: String,
    pub user_id: String,
}

pub async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<Device, ApiError> {
    authenticate_hash(state, &device_token_hash(headers)?).await
}

pub(crate) fn device_token_hash(headers: &HeaderMap) -> Result<[u8; 32], ApiError> {
    let token = bearer(headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()))
        .ok_or_else(ApiError::unauthorized)?;
    Ok(hash_secret(token))
}

pub(crate) async fn authenticate_hash(
    state: &AppState,
    token_hash: &[u8; 32],
) -> Result<Device, ApiError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, user_id FROM devices WHERE token_hash = $1 AND revoked_at IS NULL",
    )
    .bind(token_hash.as_slice())
    .fetch_optional(&state.pool)
    .await?;
    row.map(|(id, user_id)| Device { id, user_id })
        .ok_or_else(ApiError::unauthorized)
}

pub fn router(state: Arc<AppState>) -> Router {
    let web = crate::web::Web::new(&state.config.server);
    let cap = state.config.anchor_policy.max_body_bytes;
    let blob_cap = usize::try_from(state.config.blob.max_bytes).unwrap_or(usize::MAX);
    Router::new()
        .merge(owner::routes())
        .merge(web.routes())
        .route("/v1/pairings", post(pairing::start))
        .route("/v1/pairings/poll", post(pairing::poll))
        .route("/auth/login", get(pairing::login_page))
        .route("/auth/approve", post(pairing::approve))
        .route("/auth/callback", get(auth::callback))
        .route("/v1/devices/{id}", delete(pairing::revoke_device))
        .route("/v1/anchors", post(anchors::post_anchors))
        .route("/v1/live", get(live::stream))
        .route("/v1/bundles", post(submission::start))
        .route("/v1/bundles/{id}/complete", post(submission::complete))
        .route("/v1/github/link", post(github_api::link))
        .route(
            "/v1/github/projects/{project_id}/sync",
            post(github_api::sync),
        )
        .route(
            "/v1/github/projects/{project_id}",
            delete(github_api::unlink),
        )
        .route("/v1/projects/merge", post(aliases::merge))
        .route("/v1/projects/merge/{from_id}", delete(aliases::unmerge))
        .route("/v1/me", get(views::get_me).delete(views::delete_me))
        .merge(
            Router::new()
                .route("/v1/users/{user_id}/projects", get(views::list_projects))
                .route("/api/public/profiles/{handle}", get(visibility::by_handle))
                .layer(axum::middleware::map_response(owner::uncacheable)),
        )
        .route(
            "/v1/users/{user_id}/projects/{project_id}/timeline",
            get(views::project_timeline),
        )
        .route("/auth/review", get(review::login))
        .route("/review", get(review::redirect_to_slash))
        .route("/review/", get(review::index))
        .route("/review/app.js", get(review::script))
        .route("/review/style.css", get(review::style))
        .route("/v1/review/me", get(review::me))
        .route("/v1/review/logout", post(review::logout))
        .route("/v1/review/submissions", get(review_api::list))
        .route("/review/submissions/{id}", get(review_api::page))
        .route("/v1/review/submissions/{id}", get(review_api::report))
        .route(
            "/v1/review/submissions/{id}/verdicts",
            get(review_api::verdicts).post(review_api::append_verdict),
        )
        .route(
            "/v1/review/submissions/{id}/export",
            get(review_api::export),
        )
        .route("/v1/review/submissions/{id}/view", get(review_api::view))
        .route(
            "/v1/review/submissions/{id}/timeline",
            get(review_api::timeline),
        )
        .route(
            "/v1/review/submissions/{id}/frames",
            get(review_api::frames),
        )
        .route(
            "/v1/review/submissions/{id}/frames/{frame_id}",
            get(review_api::frame),
        )
        .layer(DefaultBodyLimit::max(cap))
        // The local blob store's upload route carries the whole bundle, so it
        // has its own (64 MB `[blob] max_bytes`) body limit.
        .merge(
            Router::new()
                .route("/v1/blobs/{*key}", put(submission::local_put))
                .layer(DefaultBodyLimit::max(blob_cap)),
        )
        .fallback(
            move |axum::extract::State(state): axum::extract::State<Arc<AppState>>, request| {
                let web = web.clone();
                async move { web.serve(&state, request).await }
            },
        )
        .with_state(state)
}
