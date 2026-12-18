//! Anonymous publication policy shared by all public readers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Serialize;
use sqlx::PgConnection;

use crate::aliases::{self, AliasMap};
use crate::app::AppState;
use crate::craft::project_craft_in;
use crate::error::ApiError;
use crate::fanout::Totals;
use crate::github::valid_repo_name;
use crate::merge::project_totals_in;
use crate::progress::{Progress, progress_in};
use crate::store::read_snapshot;

#[derive(sqlx::FromRow)]
pub(crate) struct ProjectSharing {
    pub(crate) project_id: String,
    pub(crate) project_name: String,
    pub(crate) share_on_profile: bool,
    repo_id: Option<i64>,
    repo_name: Option<String>,
}

impl ProjectSharing {
    fn public_repo(&self) -> Option<(i64, &str)> {
        let (id, name) = (self.repo_id?, self.repo_name.as_deref()?);
        (id > 0 && valid_repo_name(name)).then_some((id, name))
    }

    pub(crate) fn has_public_repo(&self) -> bool {
        self.public_repo().is_some()
    }
}

pub(crate) async fn project_sharing(
    state: &AppState,
    conn: &mut PgConnection,
    user_id: &str,
) -> Result<Vec<ProjectSharing>, sqlx::Error> {
    let now_ms = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let ttl_ms = (state.config.github.public_visibility_ttl_sec.min(3600) * 1000) as i64;
    sqlx::query_as(
        "SELECT p.project_id, p.project_name, p.share_on_profile,
                l.github_repo_id AS repo_id, l.full_name AS repo_name
         FROM projects p
         LEFT JOIN (linked_repos l JOIN repo_sharing_checks r USING (github_repo_id))
           ON p.user_id = l.user_id AND p.project_id = l.project_id
           AND NOT l.repo_private AND NOT r.repo_private
           AND l.checked_at_ms > $2 AND l.checked_at_ms <= $3
           AND r.checked_at_ms > $2 AND r.checked_at_ms <= $3
         WHERE p.user_id = $1
         ORDER BY p.project_name, p.project_id",
    )
    .bind(user_id)
    .bind((now_ms - ttl_ms).max(0))
    .bind(now_ms)
    .fetch_all(conn)
    .await
}

pub(crate) struct SharedGroup {
    name: String,
    members: Vec<String>,
}

pub(crate) fn shared_groups(
    rows: &[ProjectSharing],
    aliases: &AliasMap,
) -> BTreeMap<String, SharedGroup> {
    let by_id: BTreeMap<_, _> = rows.iter().map(|p| (p.project_id.as_str(), p)).collect();
    let mut groups = BTreeMap::<_, BTreeSet<_>>::new();
    // Include alias sources even when their metadata is missing. Any
    // dangling member, cyclic chain or unknown visibility excludes the group.
    for id in by_id.keys().copied().chain(aliases.sources()) {
        groups.entry(aliases.resolve(id)).or_default().insert(id);
    }
    groups
        .into_iter()
        .filter_map(|(root, members)| {
            if aliases.is_alias(&root) {
                return None;
            }
            let repo = by_id.get(root.as_str())?.public_repo()?;
            let unanimous = members.iter().all(|id| {
                by_id.get(id).is_some_and(|p| {
                    p.share_on_profile
                        && p.public_repo().is_some_and(|(member_id, member_name)| {
                            member_id == repo.0 && member_name.eq_ignore_ascii_case(repo.1)
                        })
                })
            });
            // Publish the checked repository basename. Local Project metadata
            // can contain identifying folder names and is owner-only.
            let (_, name) = repo.1.split_once('/')?;
            unanimous.then(|| {
                (
                    root,
                    SharedGroup {
                        name: name.to_owned(),
                        members: members.into_iter().map(str::to_owned).collect(),
                    },
                )
            })
        })
        .collect()
}

#[derive(Default, Serialize)]
pub(crate) struct PublicTotals {
    human_active_sec: u64,
    struggle_credit_sec: u64,
    agent_compute_sec: u64,
}

impl PublicTotals {
    fn add(&mut self, totals: &Totals) {
        self.human_active_sec += totals.human_active_sec;
        self.struggle_credit_sec += totals.struggle_credit_sec;
        self.agent_compute_sec += totals.agent_compute_sec;
    }
}

#[derive(Serialize)]
pub(crate) struct PublicProject {
    project_name: String,
    #[serde(flatten)]
    totals: PublicTotals,
    #[serde(skip_serializing_if = "Option::is_none")]
    verification_loop_minute_start_ms: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct PublicProfile {
    handle: String,
    pub(crate) projects: Vec<PublicProject>,
    totals: PublicTotals,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<Progress>,
}

pub(crate) enum AccountLookup<'a> {
    Handle(&'a str),
    UserId(&'a str),
}

#[derive(Serialize)]
pub(crate) struct ProfileResponse {
    profile_url: String,
    #[serde(flatten)]
    profile: PublicProfile,
}

pub(crate) async fn public_profile(
    state: &AppState,
    account: AccountLookup<'_>,
) -> Result<Option<PublicProfile>, sqlx::Error> {
    let mut tx = read_snapshot(&state.pool).await?;
    // The legacy Projects list serves names and time only.
    let by_handle = matches!(account, AccountLookup::Handle(_));
    let (query, value) = match account {
        AccountLookup::Handle(handle) => (
            "SELECT id, public_handle FROM users WHERE profile_public AND public_handle = $1",
            handle,
        ),
        AccountLookup::UserId(id) => (
            "SELECT id, public_handle FROM users WHERE profile_public AND id = $1",
            id,
        ),
    };
    let Some((user_id, handle)): Option<(String, String)> = sqlx::query_as(query)
        .bind(value)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(None);
    };
    let aliases = aliases::load(&mut *tx, &user_id).await?;
    let rows = project_sharing(state, &mut tx, &user_id).await?;
    let groups = shared_groups(&rows, &aliases);
    let mut profile = PublicProfile {
        handle,
        projects: Vec::new(),
        totals: PublicTotals::default(),
        progress: by_handle.then(Progress::default),
    };
    if !groups.is_empty() {
        let allowed: Vec<_> = groups
            .values()
            .flat_map(|g| g.members.iter().cloned())
            .collect();
        let mut totals = project_totals_in(&mut tx, &user_id, &aliases, Some(&allowed)).await?;
        let mut craft = if by_handle {
            profile.progress = Some(progress_in(&mut tx, &user_id, Some(&allowed)).await?);
            project_craft_in(&mut tx, &user_id, &aliases, Some(&allowed)).await?
        } else {
            BTreeMap::new()
        };
        for (id, group) in groups {
            let total = totals.remove(&id).unwrap_or_default();
            profile.totals.add(&total);
            let mut project = PublicProject {
                project_name: group.name,
                totals: PublicTotals::default(),
                verification_loop_minute_start_ms: craft
                    .remove(&id)
                    .and_then(|c| c.verification_loop_minute_start_ms),
            };
            project.totals.add(&total);
            profile.projects.push(project);
        }
        profile
            .projects
            .sort_by(|a, b| a.project_name.cmp(&b.project_name));
    }
    tx.commit().await?;
    Ok(Some(profile))
}

pub(crate) async fn by_handle(
    State(state): State<Arc<AppState>>,
    Path(handle): Path<String>,
) -> Result<Json<ProfileResponse>, ApiError> {
    let profile = public_profile(&state, AccountLookup::Handle(&handle))
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found"))?;
    let origin = url::Url::parse(&state.config.server.public_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?
        .origin()
        .ascii_serialization();
    let profile_url = format!("{origin}/u/{}", profile.handle);
    Ok(Json(ProfileResponse {
        profile_url,
        profile,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sharing(id: &str, repo_id: i64, repo: &str) -> ProjectSharing {
        ProjectSharing {
            project_id: id.into(),
            project_name: format!("Local {id}"),
            share_on_profile: true,
            repo_id: Some(repo_id),
            repo_name: Some(repo.into()),
        }
    }

    #[test]
    fn malformed_or_conflicting_alias_groups_leave_unrelated_groups_visible() {
        let rows = [
            sharing("root", 1, "org/root"),
            sharing("conflict", 2, "org/conflict"),
            sharing("cycle-a", 1, "org/root"),
            sharing("cycle-b", 1, "org/root"),
            sharing("dangling", 1, "org/root"),
            sharing("visible", 3, "org/visible"),
        ];
        let aliases = AliasMap::new(
            [
                ("conflict", "root"),
                ("cycle-a", "cycle-b"),
                ("cycle-b", "cycle-a"),
                ("dangling", "missing-root"),
                ("missing-source", "dangling"),
            ]
            .map(|(from, to)| (from.into(), to.into())),
        );
        let groups = shared_groups(&rows, &aliases);
        assert_eq!(groups.keys().collect::<Vec<_>>(), ["visible"]);

        let aliases = AliasMap::new([("missing-source".into(), "root".into())]);
        assert!(!shared_groups(&rows, &aliases).contains_key("root"));
    }
}
