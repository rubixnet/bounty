//! A credential-free render model and same-origin reads for the owner.
use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::stream::{self, Stream, StreamExt};
use serde::Serialize;
use tokio::time::{Instant, timeout_at};

use super::{OwnerSession, now_ms, session};
use crate::aliases;
use crate::app::AppState;
use crate::craft::{Craft, project_craft_in};
use crate::error::ApiError;
use crate::fanout::{Totals, next_event};
use crate::merge::project_totals_in;
use crate::progress::{Progress, progress_in};
use crate::store::read_snapshot;

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/owner/dashboard", get(read))
        .route("/api/owner/live", get(live))
}

#[derive(Serialize)]
pub(crate) struct Dashboard {
    display_name: String,
    totals: Totals,
    projects: Vec<Project>,
    progress: Progress,
}

#[derive(Serialize)]
struct Project {
    project_id: String,
    project_name: String,
    #[serde(flatten)]
    totals: Totals,
    craft: Craft,
}

pub(crate) async fn snapshot(state: &AppState, owner: OwnerSession) -> Result<Dashboard, ApiError> {
    let mut tx = read_snapshot(&state.pool).await?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT project_id, project_name FROM projects
         WHERE user_id = $1 ORDER BY project_name, project_id",
    )
    .bind(&owner.user_id)
    .fetch_all(&mut *tx)
    .await?;
    let aliases = aliases::load(&mut *tx, &owner.user_id).await?;
    let by_project = project_totals_in(&mut tx, &owner.user_id, &aliases, None).await?;
    let mut craft = project_craft_in(&mut tx, &owner.user_id, &aliases, None).await?;
    let progress = progress_in(&mut tx, &owner.user_id, None).await?;
    tx.commit().await?;
    let projects = rows
        .into_iter()
        .filter(|(id, _)| !aliases.is_alias(id))
        .map(|(project_id, project_name)| Project {
            totals: by_project.get(&project_id).copied().unwrap_or_default(),
            craft: craft.remove(&project_id).unwrap_or_default(),
            project_id,
            project_name,
        })
        .collect();
    Ok(Dashboard {
        display_name: owner.display_name,
        totals: Totals::sum(by_project.values()),
        projects,
        progress,
    })
}

async fn read_session(state: &AppState, headers: &HeaderMap) -> Result<OwnerSession, ApiError> {
    let origin = state.config.server.public_url.trim_end_matches('/');
    if headers
        .get_all(header::ORIGIN)
        .iter()
        .any(|value| value != origin)
        || headers
            .get_all("sec-fetch-site")
            .iter()
            .any(|value| value != "same-origin" && value != "none")
    {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    session(state, headers).await
}

async fn read(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Dashboard>, ApiError> {
    let owner = read_session(&state, &headers).await?;
    Ok(Json(snapshot(&state, owner).await?))
}

async fn live(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let owner = read_session(&state, &headers).await?;
    let receiver = state.fanout.subscribe(&owner.user_id);
    let remaining = owner.expires_at_ms.saturating_sub(now_ms(&state)).max(0) as u64;
    let deadline = Instant::now() + Duration::from_millis(remaining);
    let refresh = || Ok(Event::default().event("refresh").data("{}"));
    // Subscribe before the first refresh. A new connection, a fanout update
    // and a lag signal all ask the browser to read the current snapshot.
    let events = stream::iter([refresh()]).chain(stream::unfold(receiver, move |mut receiver| {
        let state = Arc::clone(&state);
        async move {
            timeout_at(deadline, next_event(&mut receiver))
                .await
                .ok()??;
            let valid = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM owner_sessions
                                   WHERE token_hash = $1 AND expires_at_ms > $2)",
            )
            .bind(owner.token_hash.as_slice())
            .bind(now_ms(&state))
            .fetch_one(&state.pool)
            .await;
            matches!(valid, Ok(true)).then(|| (refresh(), receiver))
        }
    }));
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}
