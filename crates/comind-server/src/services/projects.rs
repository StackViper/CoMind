use comind_core::validate::{self, validate_slug};
use comind_core::{AddProjectMemberRequest, CreateProjectRequest, ProjectRef};
use serde_json::json;
use uuid::Uuid;

use super::{ProjectRow, audit, resolve_project, resolve_team};
use crate::app::AppState;
use crate::auth::Principal;
use crate::db::user_tx;
use crate::error::{AppError, AppResult};

/// Projects the caller is a member of.
pub async fn list(state: &AppState, p: &Principal) -> AppResult<Vec<ProjectRef>> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let rows: Vec<ProjectRow> = sqlx::query_as(
        "select pr.id, pr.team_id, pr.slug, pr.name, t.slug as team_slug
         from comind.project_members pm
         join comind.projects pr on pr.id = pm.project_id
         join comind.teams t on t.id = pr.team_id
         where pm.user_id = $1 order by t.slug, pr.slug",
    )
    .bind(p.user_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows.iter().map(ProjectRow::to_ref).collect())
}

/// Any team member may create a project; the creator becomes its maintainer.
pub async fn create(
    state: &AppState,
    p: &Principal,
    req: CreateProjectRequest,
) -> AppResult<ProjectRef> {
    let slug = validate_slug("slug", &req.slug)?;
    let name = req
        .name
        .as_deref()
        .map(validate::clean_text)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| slug.clone());
    if name.chars().count() > comind_core::limits::TEAM_NAME {
        return Err(AppError::bad_request("name is too long"));
    }
    let description = req
        .description
        .as_deref()
        .map(validate::clean_text)
        .filter(|d| !d.is_empty());
    let team_slug = req
        .team
        .as_deref()
        .map(|s| validate_slug("team", s))
        .transpose()?;

    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let team = resolve_team(&mut tx, p.user_id, team_slug.as_deref()).await?;
    let (exists,): (bool,) = sqlx::query_as(
        "select exists (select 1 from comind.projects where team_id = $1 and slug = $2)",
    )
    .bind(team.id)
    .bind(&slug)
    .fetch_one(&mut *tx)
    .await?;
    if exists {
        return Err(AppError::Conflict(format!(
            "project '{}/{slug}' already exists; ask its maintainer to add you",
            team.slug
        )));
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "insert into comind.projects (team_id, slug, name, description, created_by) values ($1, $2, $3, $4, $5) returning id",
    )
    .bind(team.id)
    .bind(&slug)
    .bind(&name)
    .bind(&description)
    .bind(p.user_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("insert into comind.project_members (project_id, user_id, role, added_by) values ($1, $2, 'maintainer', $2)")
        .bind(id)
        .bind(p.user_id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        Some(team.id),
        Some(p.user_id),
        Some(p.agent_id),
        "project.created",
        Some("project"),
        Some(id),
        json!({"slug": slug}),
    )
    .await?;
    tx.commit().await?;
    Ok(ProjectRef {
        id: id.to_string(),
        slug,
        name,
        team_slug: team.slug,
    })
}

/// Adds a teammate (by handle) to a project. Allowed for team admins, maintainers and the creator (enforced by RLS).
pub async fn add_member(
    state: &AppState,
    p: &Principal,
    req: AddProjectMemberRequest,
) -> AppResult<ProjectRef> {
    if !matches!(req.role.as_str(), "member" | "maintainer") {
        return Err(AppError::bad_request("role must be member or maintainer"));
    }
    let handle = req.handle.trim().trim_start_matches('@').to_lowercase();
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let project = resolve_project(&mut tx, p, &req.project, false).await?;
    let user: Option<(Uuid,)> = sqlx::query_as(
        "select user_id from comind.team_members where team_id = $1 and handle = $2",
    )
    .bind(project.team_id)
    .bind(&handle)
    .fetch_optional(&mut *tx)
    .await?;
    let (user_id,) = user.ok_or_else(|| {
        AppError::NotFound(format!(
            "no teammate with handle '{handle}' in team '{}'",
            project.team_slug
        ))
    })?;
    let (can_manage,): (bool,) = sqlx::query_as("select comind.can_manage_project($1)")
        .bind(project.id)
        .fetch_one(&mut *tx)
        .await?;
    if !can_manage {
        return Err(AppError::Forbidden(
            "only team admins, project maintainers or the project creator can add members".into(),
        ));
    }
    sqlx::query(
        "insert into comind.project_members (project_id, user_id, role, added_by) values ($1, $2, $3, $4)
         on conflict (project_id, user_id) do nothing",
    )
    .bind(project.id)
    .bind(user_id)
    .bind(&req.role)
    .bind(p.user_id)
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        Some(project.team_id),
        Some(p.user_id),
        Some(p.agent_id),
        "project.member_added",
        Some("project"),
        Some(project.id),
        json!({"user_id": user_id, "role": req.role}),
    )
    .await?;
    tx.commit().await?;
    Ok(project.to_ref())
}
