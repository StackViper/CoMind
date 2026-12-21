//! Business logic. Functions that take a `&mut PgConnection` expect to run
//! inside `db::user_tx`, i.e. as `comind_app` under row-level security.

pub mod context;
pub mod projects;
pub mod requests;
pub mod search;
pub mod teams;
pub mod watch;

use chrono::{DateTime, SecondsFormat, Utc};
use comind_core::limits::CONTEXT_URI_SCHEME;
use comind_core::validate::validate_project_ref;
use comind_core::{AgentRef, AuthorRef, ContextDetails, ContextEntryView, ProjectRef};
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{AppError, AppResult};

pub fn iso(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn entry_uri(team_slug: &str, project_slug: &str, id: Uuid) -> String {
    format!("{CONTEXT_URI_SCHEME}://{team_slug}/{project_slug}/context/{id}")
}

#[allow(clippy::too_many_arguments)]
pub async fn audit(
    conn: &mut PgConnection,
    team_id: Option<Uuid>,
    actor: Option<Uuid>,
    agent: Option<Uuid>,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<Uuid>,
    metadata: serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into comind.audit_logs (team_id, actor_user_id, agent_id, action, target_type, target_id, metadata)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(team_id)
    .bind(actor)
    .bind(agent)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(Json(metadata))
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TeamRow {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub role: String,
    pub handle: String,
}

impl TeamRow {
    pub fn is_admin(&self) -> bool {
        self.role == "owner" || self.role == "admin"
    }
}

/// Picks one of the caller's teams: by slug, or the only one they belong to.
pub async fn resolve_team(
    conn: &mut PgConnection,
    user_id: Uuid,
    slug: Option<&str>,
) -> AppResult<TeamRow> {
    let teams: Vec<TeamRow> = sqlx::query_as(
        "select t.id, t.slug, t.name, m.role, m.handle
         from comind.team_members m join comind.teams t on t.id = m.team_id
         where m.user_id = $1 and ($2::text is null or t.slug = $2)
         order by t.created_at",
    )
    .bind(user_id)
    .bind(slug)
    .fetch_all(conn)
    .await?;
    match (teams.len(), slug) {
        (0, Some(s)) => Err(AppError::NotFound(format!(
            "you are not a member of team '{s}'"
        ))),
        (0, None) => Err(AppError::NotFound(
            "you are not a member of any team".into(),
        )),
        (1, _) => Ok(teams.into_iter().next().expect("one team")),
        _ => Err(AppError::bad_request(format!(
            "you belong to several teams ({}); specify one",
            teams
                .iter()
                .map(|t| t.slug.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProjectRow {
    pub id: Uuid,
    pub team_id: Uuid,
    pub slug: String,
    pub name: String,
    pub team_slug: String,
}

impl ProjectRow {
    pub fn to_ref(&self) -> ProjectRef {
        ProjectRef {
            id: self.id.to_string(),
            slug: self.slug.clone(),
            name: self.name.clone(),
            team_slug: self.team_slug.clone(),
        }
    }
}

/// Resolves `slug`, `team/slug` or a project UUID among projects visible to the caller.
/// With `require_member`, also insists the caller is a project member (needed to read or write context).
pub async fn resolve_project(
    conn: &mut PgConnection,
    principal: &Principal,
    reference: &str,
    require_member: bool,
) -> AppResult<ProjectRow> {
    let reference = validate_project_ref(reference)?;
    let (id, team, slug) = match Uuid::parse_str(&reference) {
        Ok(id) => (Some(id), None, None),
        Err(_) => match reference.split_once('/') {
            Some((t, s)) => (None, Some(t.to_string()), Some(s.to_string())),
            None => (None, None, Some(reference.clone())),
        },
    };
    let rows: Vec<ProjectRow> = sqlx::query_as(
        "select p.id, p.team_id, p.slug, p.name, t.slug as team_slug
         from comind.projects p join comind.teams t on t.id = p.team_id
         where ($1::uuid is not null and p.id = $1)
            or ($1::uuid is null and p.slug = $2 and ($3::text is null or t.slug = $3))",
    )
    .bind(id)
    .bind(slug)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    let project = match rows.len() {
        0 => {
            return Err(AppError::NotFound(format!(
                "project '{reference}' not found or not shared with you; ask a project maintainer to add you"
            )));
        }
        1 => rows.into_iter().next().expect("one project"),
        _ => {
            return Err(AppError::bad_request(format!(
                "project '{reference}' exists in several of your teams; use team/project ({})",
                rows.iter()
                    .map(|r| format!("{}/{}", r.team_slug, r.slug))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    };
    if require_member {
        let (member,): (bool,) = sqlx::query_as("select comind.is_project_member($1)")
            .bind(project.id)
            .fetch_one(&mut *conn)
            .await?;
        if !member {
            return Err(AppError::Forbidden(format!(
                "you are not a member of project {}/{}; ask a project maintainer to add you",
                project.team_slug, project.slug
            )));
        }
    }
    let _ = principal;
    Ok(project)
}

/// Column list shared by every query that returns full context entries.
#[macro_export]
macro_rules! entry_columns {
    () => {
        "e.id, e.team_id, e.project_id, p.slug as project_slug, p.name as project_name, t.slug as team_slug,
         e.author_id, u.display_name as author_name, tm.handle as author_handle,
         a.name as agent_name, a.client_type as agent_client_type,
         e.title, e.summary, e.category, e.details, e.files, e.branch, e.commits, e.tags, e.repository,
         e.version, e.flagged, e.flag_reasons, e.created_at, e.updated_at"
    };
}

#[macro_export]
macro_rules! entry_joins {
    () => {
        " from comind.context_entries e
         join comind.projects p on p.id = e.project_id
         join comind.teams t on t.id = e.team_id
         join comind.users u on u.id = e.author_id
         left join comind.team_members tm on tm.team_id = e.team_id and tm.user_id = e.author_id
         left join comind.agents a on a.id = e.agent_id "
    };
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EntryRow {
    pub id: Uuid,
    pub team_id: Uuid,
    pub project_id: Uuid,
    pub project_slug: String,
    pub project_name: String,
    pub team_slug: String,
    pub author_id: Uuid,
    pub author_name: String,
    pub author_handle: Option<String>,
    pub agent_name: Option<String>,
    pub agent_client_type: Option<String>,
    pub title: String,
    pub summary: String,
    pub category: String,
    pub details: Json<ContextDetails>,
    pub files: Vec<String>,
    pub branch: Option<String>,
    pub commits: Vec<String>,
    pub tags: Vec<String>,
    pub repository: Option<String>,
    pub version: i32,
    pub flagged: bool,
    pub flag_reasons: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl EntryRow {
    pub fn uri(&self) -> String {
        entry_uri(&self.team_slug, &self.project_slug, self.id)
    }

    pub fn author(&self) -> AuthorRef {
        AuthorRef {
            user_id: self.author_id.to_string(),
            handle: self.author_handle.clone(),
            display_name: self.author_name.clone(),
        }
    }

    pub fn into_view(self) -> ContextEntryView {
        let uri = self.uri();
        let author = self.author();
        let agent = match (self.agent_name, self.agent_client_type) {
            (Some(name), Some(client_type)) => Some(AgentRef { name, client_type }),
            _ => None,
        };
        ContextEntryView {
            id: self.id.to_string(),
            uri,
            project: ProjectRef {
                id: self.project_id.to_string(),
                slug: self.project_slug,
                name: self.project_name,
                team_slug: self.team_slug,
            },
            title: self.title,
            summary: self.summary,
            category: self.category,
            details: self.details.0,
            files: self.files,
            branch: self.branch,
            commits: self.commits,
            tags: self.tags,
            repository: self.repository,
            author,
            agent,
            version: self.version,
            created_at: iso(self.created_at),
            updated_at: iso(self.updated_at),
            flagged: self.flagged,
            flag_reasons: self.flag_reasons,
            relevance: None,
            matched_terms: None,
        }
    }
}
