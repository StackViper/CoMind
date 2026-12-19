//! Team bootstrap, invites, joining and identity.

use chrono::{Duration, Utc};
use comind_core::validate::{self, slugify, validate_slug};
use comind_core::{
    AgentView, AuthResponse, CreateInviteRequest, CreateTeamRequest, InviteView, JoinTeamRequest,
    MeResponse, MembershipView, ProjectRef, TeamRef, UserView,
};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ProjectRow, audit, iso, resolve_team};
use crate::app::AppState;
use crate::auth::{
    Principal, generate_invite_code, generate_token, hash_invite, normalize_invite_code,
};
use crate::db::{system_tx, user_tx};
use crate::error::{AppError, AppResult};

const INVITE_DEFAULT_USES: i32 = 10;
const INVITE_DEFAULT_HOURS: i64 = 24 * 7;

fn base_slug(name: &str, max: usize) -> String {
    let s: String = slugify(name).chars().take(max).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "member".into() } else { s }
}

async fn slug_taken(
    conn: &mut PgConnection,
    sql: &'static str,
    scope: Option<Uuid>,
    slug: &str,
) -> Result<bool, sqlx::Error> {
    let (taken,): (bool,) = sqlx::query_as(sql)
        .bind(scope)
        .bind(slug)
        .fetch_one(conn)
        .await?;
    Ok(taken)
}

/// First free `base`, `base-2`, `base-3`, … within the scope.
async fn unique_slug(
    conn: &mut PgConnection,
    sql: &'static str,
    scope: Option<Uuid>,
    base: &str,
) -> Result<String, sqlx::Error> {
    for i in 1..=50 {
        let candidate = if i == 1 {
            base.to_string()
        } else {
            format!("{base}-{i}")
        };
        if !slug_taken(conn, sql, scope, &candidate).await? {
            return Ok(candidate);
        }
    }
    let suffix: u16 = rand::random();
    Ok(format!("{base}-{suffix:x}"))
}

const TEAM_SLUG_TAKEN: &str =
    "select exists (select 1 from comind.teams where $1::uuid is null and slug = $2)";
const HANDLE_TAKEN: &str =
    "select exists (select 1 from comind.team_members where team_id = $1 and handle = $2)";

async fn insert_agent(
    conn: &mut PgConnection,
    user_id: Uuid,
    name: &str,
    client_type: &str,
) -> Result<(Uuid, String), sqlx::Error> {
    let (token, hash, prefix) = generate_token();
    let (id,): (Uuid,) = sqlx::query_as(
        "insert into comind.agents (user_id, name, client_type, token_hash, token_prefix) values ($1, $2, $3, $4, $5) returning id",
    )
    .bind(user_id)
    .bind(name)
    .bind(client_type)
    .bind(hash)
    .bind(prefix)
    .fetch_one(conn)
    .await?;
    Ok((id, token))
}

async fn insert_invite(
    conn: &mut PgConnection,
    team_id: Uuid,
    project_ids: &[Uuid],
    role: &str,
    max_uses: i32,
    hours: i64,
    created_by: Uuid,
) -> Result<(String, chrono::DateTime<Utc>), sqlx::Error> {
    let code = generate_invite_code();
    let normalized = normalize_invite_code(&code).expect("generated codes normalize");
    let expires_at = Utc::now() + Duration::hours(hours);
    sqlx::query(
        "insert into comind.invite_codes (team_id, code_hash, project_ids, role, max_uses, expires_at, created_by)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(team_id)
    .bind(hash_invite(&normalized))
    .bind(project_ids)
    .bind(role)
    .bind(max_uses)
    .bind(expires_at)
    .bind(created_by)
    .execute(conn)
    .await?;
    Ok((code, expires_at))
}

fn invite_url(state: &AppState, code: &str) -> String {
    format!("{}/join/{code}", state.config.public_url)
}

/// All memberships of a user, with the projects they belong to. Runs as the user (RLS).
pub async fn memberships(conn: &mut PgConnection, user_id: Uuid) -> AppResult<Vec<MembershipView>> {
    #[derive(sqlx::FromRow)]
    struct M {
        team_id: Uuid,
        slug: String,
        name: String,
        role: String,
        handle: String,
    }
    let teams: Vec<M> = sqlx::query_as(
        "select t.id as team_id, t.slug, t.name, m.role, m.handle
         from comind.team_members m join comind.teams t on t.id = m.team_id
         where m.user_id = $1 order by t.created_at",
    )
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?;
    let projects: Vec<ProjectRow> = sqlx::query_as(
        "select p.id, p.team_id, p.slug, p.name, t.slug as team_slug
         from comind.project_members pm
         join comind.projects p on p.id = pm.project_id
         join comind.teams t on t.id = p.team_id
         where pm.user_id = $1 order by p.slug",
    )
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(teams
        .into_iter()
        .map(|m| MembershipView {
            projects: projects
                .iter()
                .filter(|p| p.team_id == m.team_id)
                .map(ProjectRow::to_ref)
                .collect(),
            team: TeamRef {
                id: m.team_id.to_string(),
                slug: m.slug,
                name: m.name,
            },
            role: m.role,
            handle: m.handle,
        })
        .collect())
}

/// Creates a user, a team they own, their first agent token, an optional first project and an invite.
pub async fn create_team(state: &AppState, req: CreateTeamRequest) -> AppResult<AuthResponse> {
    let team_name = validate::team_name(&req.team_name)?;
    let display_name = validate::display_name(&req.display_name)?;
    let email = validate::validate_email(req.email.as_deref())?;
    let agent_name = validate::agent_name(&req.agent_name)?;
    let client_type = validate::validate_client_type(&req.client_type)?;
    let explicit_slug = req
        .team_slug
        .as_deref()
        .map(|s| validate_slug("team_slug", s))
        .transpose()?;
    let project_slug = req
        .project_slug
        .as_deref()
        .map(|s| validate_slug("project_slug", s))
        .transpose()?;
    let project_name = req
        .project_name
        .as_deref()
        .map(validate::clean_text)
        .filter(|s| !s.is_empty());

    let mut tx = system_tx(&state.pool).await?;
    let team_slug = match explicit_slug {
        Some(slug) => {
            if slug_taken(&mut tx, TEAM_SLUG_TAKEN, None, &slug).await? {
                return Err(AppError::Conflict(format!(
                    "team slug '{slug}' is taken; choose another"
                )));
            }
            slug
        }
        None => unique_slug(&mut tx, TEAM_SLUG_TAKEN, None, &base_slug(&team_name, 56)).await?,
    };

    let (user_id,): (Uuid,) = sqlx::query_as(
        "insert into comind.users (display_name, email) values ($1, $2) returning id",
    )
    .bind(&display_name)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;
    let (team_id,): (Uuid,) = sqlx::query_as(
        "insert into comind.teams (name, slug, created_by) values ($1, $2, $3) returning id",
    )
    .bind(&team_name)
    .bind(&team_slug)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    let handle = base_slug(&display_name, 56);
    sqlx::query("insert into comind.team_members (team_id, user_id, role, handle) values ($1, $2, 'owner', $3)")
        .bind(team_id)
        .bind(user_id)
        .bind(&handle)
        .execute(&mut *tx)
        .await?;
    let (agent_id, token) = insert_agent(&mut tx, user_id, &agent_name, &client_type).await?;

    let mut project_ids = Vec::new();
    if let Some(slug) = &project_slug {
        let name = project_name.clone().unwrap_or_else(|| slug.clone());
        let (project_id,): (Uuid,) = sqlx::query_as(
            "insert into comind.projects (team_id, slug, name, created_by) values ($1, $2, $3, $4) returning id",
        )
        .bind(team_id)
        .bind(slug)
        .bind(&name)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("insert into comind.project_members (project_id, user_id, role, added_by) values ($1, $2, 'maintainer', $2)")
            .bind(project_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        project_ids.push(project_id);
    }

    let (code, expires_at) = insert_invite(
        &mut tx,
        team_id,
        &project_ids,
        "member",
        INVITE_DEFAULT_USES,
        INVITE_DEFAULT_HOURS,
        user_id,
    )
    .await?;

    audit(
        &mut tx,
        Some(team_id),
        Some(user_id),
        Some(agent_id),
        "team.created",
        Some("team"),
        Some(team_id),
        json!({"slug": team_slug}),
    )
    .await?;
    audit(
        &mut tx,
        Some(team_id),
        Some(user_id),
        Some(agent_id),
        "agent.registered",
        Some("agent"),
        Some(agent_id),
        json!({"client_type": client_type}),
    )
    .await?;
    tx.commit().await?;

    let mut conn = user_tx(&state.pool, user_id).await?;
    let membership = memberships(&mut conn, user_id)
        .await?
        .into_iter()
        .find(|m| m.team.id == team_id.to_string());
    conn.commit().await?;
    let membership = membership
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("membership missing after create")))?;

    Ok(AuthResponse {
        token: Some(token),
        user: UserView {
            id: user_id.to_string(),
            display_name,
        },
        agent: AgentView {
            id: agent_id.to_string(),
            name: agent_name,
            client_type,
        },
        invite: Some(InviteView {
            url: invite_url(state, &code),
            code,
            team_slug: team_slug.clone(),
            projects: project_slug.into_iter().collect(),
            role: "member".into(),
            max_uses: INVITE_DEFAULT_USES,
            expires_at: iso(expires_at),
        }),
        membership,
    })
}

#[derive(sqlx::FromRow)]
struct InviteRow {
    id: Uuid,
    team_id: Uuid,
    project_ids: Vec<Uuid>,
    role: String,
    max_uses: i32,
    use_count: i32,
    expires_at: chrono::DateTime<Utc>,
    revoked_at: Option<chrono::DateTime<Utc>>,
}

/// Redeems an invite. A caller that is already authenticated keeps their identity
/// (multi-team); otherwise a new user and agent token are created.
pub async fn join_team(
    state: &AppState,
    req: JoinTeamRequest,
    existing: Option<Principal>,
) -> AppResult<AuthResponse> {
    let invalid = || AppError::Forbidden("invite code is invalid, expired or used up".into());
    let normalized = normalize_invite_code(&req.code).ok_or_else(invalid)?;
    let display_name = validate::display_name(&req.display_name)?;
    let email = validate::validate_email(req.email.as_deref())?;
    let agent_name = validate::agent_name(&req.agent_name)?;
    let client_type = validate::validate_client_type(&req.client_type)?;
    let requested_handle = req
        .handle
        .as_deref()
        .map(|h| validate_slug("handle", h))
        .transpose()?;

    let mut tx = system_tx(&state.pool).await?;
    let invite: InviteRow = sqlx::query_as(
        "select id, team_id, project_ids, role, max_uses, use_count, expires_at, revoked_at
         from comind.invite_codes where code_hash = $1 for update",
    )
    .bind(hash_invite(&normalized))
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(invalid)?;
    if invite.revoked_at.is_some()
        || invite.expires_at <= Utc::now()
        || invite.use_count >= invite.max_uses
    {
        return Err(invalid());
    }

    let (user_id, agent_id, agent_name, client_type, token, display_name) = match &existing {
        Some(p) => (
            p.user_id,
            p.agent_id,
            p.agent_name.clone(),
            p.client_type.clone(),
            None,
            p.display_name.clone(),
        ),
        None => {
            let (user_id,): (Uuid,) = sqlx::query_as(
                "insert into comind.users (display_name, email) values ($1, $2) returning id",
            )
            .bind(&display_name)
            .bind(&email)
            .fetch_one(&mut *tx)
            .await?;
            let (agent_id, token) =
                insert_agent(&mut tx, user_id, &agent_name, &client_type).await?;
            (
                user_id,
                agent_id,
                agent_name,
                client_type,
                Some(token),
                display_name,
            )
        }
    };

    let already: Option<(String,)> = sqlx::query_as(
        "select handle from comind.team_members where team_id = $1 and user_id = $2",
    )
    .bind(invite.team_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if already.is_none() {
        let base = requested_handle.unwrap_or_else(|| base_slug(&display_name, 56));
        let handle = unique_slug(&mut tx, HANDLE_TAKEN, Some(invite.team_id), &base).await?;
        sqlx::query("insert into comind.team_members (team_id, user_id, role, handle) values ($1, $2, $3, $4)")
            .bind(invite.team_id)
            .bind(user_id)
            .bind(&invite.role)
            .bind(handle)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "insert into comind.project_members (project_id, user_id, role)
         select p.id, $2, 'member' from comind.projects p where p.id = any($1) and p.team_id = $3
         on conflict do nothing",
    )
    .bind(&invite.project_ids)
    .bind(user_id)
    .bind(invite.team_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("update comind.invite_codes set use_count = use_count + 1 where id = $1")
        .bind(invite.id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        Some(invite.team_id),
        Some(user_id),
        Some(agent_id),
        "team.joined",
        Some("invite"),
        Some(invite.id),
        json!({"projects": invite.project_ids.len(), "new_user": existing.is_none()}),
    )
    .await?;
    tx.commit().await?;

    let mut conn = user_tx(&state.pool, user_id).await?;
    let membership = memberships(&mut conn, user_id)
        .await?
        .into_iter()
        .find(|m| m.team.id == invite.team_id.to_string());
    conn.commit().await?;
    let membership = membership
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("membership missing after join")))?;

    Ok(AuthResponse {
        token,
        user: UserView {
            id: user_id.to_string(),
            display_name,
        },
        agent: AgentView {
            id: agent_id.to_string(),
            name: agent_name,
            client_type,
        },
        membership,
        invite: None,
    })
}

pub async fn me(state: &AppState, p: &Principal) -> AppResult<MeResponse> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let memberships = memberships(&mut tx, p.user_id).await?;
    tx.commit().await?;
    Ok(MeResponse {
        user: UserView {
            id: p.user_id.to_string(),
            display_name: p.display_name.clone(),
        },
        agent: AgentView {
            id: p.agent_id.to_string(),
            name: p.agent_name.clone(),
            client_type: p.client_type.clone(),
        },
        memberships,
    })
}

pub async fn create_invite(
    state: &AppState,
    p: &Principal,
    req: CreateInviteRequest,
) -> AppResult<InviteView> {
    if !matches!(req.role.as_str(), "member" | "admin") {
        return Err(AppError::bad_request("role must be member or admin"));
    }
    if !(1..=1000).contains(&req.max_uses) {
        return Err(AppError::bad_request("max_uses must be between 1 and 1000"));
    }
    if !(1..=24 * 30).contains(&req.expires_in_hours) {
        return Err(AppError::bad_request(
            "expires_in_hours must be between 1 and 720",
        ));
    }
    let team_slug = req
        .team
        .as_deref()
        .map(|s| validate_slug("team", s))
        .transpose()?;
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let team = resolve_team(&mut tx, p.user_id, team_slug.as_deref()).await?;
    if !team.is_admin() {
        return Err(AppError::Forbidden(format!(
            "only owners and admins of '{}' can create invites",
            team.slug
        )));
    }
    let mut project_ids = Vec::new();
    let mut project_refs: Vec<ProjectRef> = Vec::new();
    for slug in &req.projects {
        let slug = validate_slug("projects", slug)?;
        let row: Option<ProjectRow> = sqlx::query_as(
            "select p.id, p.team_id, p.slug, p.name, t.slug as team_slug
             from comind.projects p join comind.teams t on t.id = p.team_id where p.team_id = $1 and p.slug = $2",
        )
        .bind(team.id)
        .bind(&slug)
        .fetch_optional(&mut *tx)
        .await?;
        let row = row.ok_or_else(|| {
            AppError::NotFound(format!(
                "project '{slug}' not found in team '{}'",
                team.slug
            ))
        })?;
        project_ids.push(row.id);
        project_refs.push(row.to_ref());
    }
    let (code, expires_at) = insert_invite(
        &mut tx,
        team.id,
        &project_ids,
        &req.role,
        req.max_uses,
        req.expires_in_hours,
        p.user_id,
    )
    .await?;
    audit(
        &mut tx,
        Some(team.id),
        Some(p.user_id),
        Some(p.agent_id),
        "invite.created",
        Some("team"),
        Some(team.id),
        json!({"projects": project_ids.len(), "role": req.role, "max_uses": req.max_uses}),
    )
    .await?;
    tx.commit().await?;
    Ok(InviteView {
        url: invite_url(state, &code),
        code,
        team_slug: team.slug,
        projects: project_refs.into_iter().map(|p| p.slug).collect(),
        role: req.role,
        max_uses: req.max_uses,
        expires_at: iso(expires_at),
    })
}

/// Revokes the calling agent's token (logout).
pub async fn revoke_agent(state: &AppState, p: &Principal) -> AppResult<()> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    sqlx::query("update comind.agents set revoked_at = now() where id = $1 and revoked_at is null")
        .bind(p.agent_id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        None,
        Some(p.user_id),
        Some(p.agent_id),
        "agent.revoked",
        Some("agent"),
        Some(p.agent_id),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Removes a teammate: owners/admins remove members, only owners remove admins,
/// owners cannot be removed and nobody removes themselves. The database (0002)
/// enforces the same rules, drops the person's project memberships in the team
/// and, if they are in no other team, revokes their agent tokens.
pub async fn remove_member(
    state: &AppState,
    p: &Principal,
    team: Option<&str>,
    handle: &str,
) -> AppResult<()> {
    let handle = handle.trim().trim_start_matches('@').to_lowercase();
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let team = resolve_team(&mut tx, p.user_id, team).await?;
    let target: Option<(Uuid, String)> = sqlx::query_as(
        "select user_id, role from comind.team_members where team_id = $1 and handle = $2",
    )
    .bind(team.id)
    .bind(&handle)
    .fetch_optional(&mut *tx)
    .await?;
    let (user_id, role) = target
        .ok_or_else(|| AppError::NotFound(format!("no member @{handle} in team {}", team.slug)))?;
    if user_id == p.user_id {
        return Err(AppError::bad_request("you cannot remove yourself"));
    }
    let allowed = match role.as_str() {
        "member" => matches!(team.role.as_str(), "owner" | "admin"),
        "admin" => team.role == "owner",
        _ => false,
    };
    if !allowed {
        return Err(AppError::Forbidden(
            match (role.as_str(), team.role.as_str()) {
                ("owner", _) => "team owners cannot be removed",
                (_, "member") => "only team owners and admins can remove teammates",
                _ => "only team owners can remove admins",
            }
            .into(),
        ));
    }
    let removed =
        sqlx::query("delete from comind.team_members where team_id = $1 and user_id = $2")
            .bind(team.id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if removed == 0 {
        return Err(AppError::Forbidden("you cannot remove this member".into()));
    }
    audit(
        &mut tx,
        Some(team.id),
        Some(p.user_id),
        Some(p.agent_id),
        "member.removed",
        Some("user"),
        Some(user_id),
        json!({ "handle": handle, "role": role }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
