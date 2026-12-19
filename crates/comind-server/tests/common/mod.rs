#![allow(dead_code)]

use comind_core::{
    AuthResponse, Category, ContextDraft, CreateInviteRequest, CreateTeamRequest, JoinTeamRequest,
    ShareContextInput,
};
use comind_server::auth::{Principal, authenticate};
use comind_server::services::teams;
use comind_server::{AppState, Config, db};
use sqlx::PgPool;

pub async fn state(pool: PgPool) -> AppState {
    db::migrate(&pool).await.expect("migrations");
    let mut cfg = Config::for_database("unused");
    cfg.public_url = "http://comind.test".into();
    AppState::new(pool, cfg)
}

pub struct Member {
    pub auth: AuthResponse,
    pub token: String,
    pub principal: Principal,
}

pub async fn principal(state: &AppState, token: &str) -> Principal {
    authenticate(state, token).await.expect("valid token")
}

/// Creates a team with one project; returns the owner and the project invite code.
pub async fn create_team(
    state: &AppState,
    team: &str,
    owner: &str,
    project: &str,
) -> (Member, String) {
    let auth = teams::create_team(
        state,
        CreateTeamRequest {
            team_name: team.into(),
            team_slug: None,
            display_name: owner.into(),
            email: None,
            project_slug: Some(project.into()),
            project_name: None,
            agent_name: format!("{owner}-laptop"),
            client_type: "claude-code".into(),
        },
    )
    .await
    .expect("create team");
    let token = auth.token.clone().expect("token");
    let code = auth.invite.as_ref().expect("invite").code.clone();
    let principal = principal(state, &token).await;
    (
        Member {
            auth,
            token,
            principal,
        },
        code,
    )
}

pub async fn join(state: &AppState, code: &str, name: &str) -> Member {
    let auth = teams::join_team(
        state,
        JoinTeamRequest {
            code: code.into(),
            display_name: name.into(),
            email: None,
            handle: None,
            agent_name: format!("{name}-desktop"),
            client_type: "claude-code".into(),
        },
        None,
    )
    .await
    .expect("join team");
    let token = auth.token.clone().expect("token");
    let principal = principal(state, &token).await;
    Member {
        auth,
        token,
        principal,
    }
}

/// An invite for the team with no project access.
pub async fn team_only_invite(state: &AppState, admin: &Principal) -> String {
    teams::create_invite(
        state,
        admin,
        CreateInviteRequest {
            team: None,
            projects: vec![],
            role: "member".into(),
            max_uses: 5,
            expires_in_hours: 24,
        },
    )
    .await
    .expect("invite")
    .code
}

pub fn jwt_draft() -> ContextDraft {
    ContextDraft {
        title: "JWT authentication middleware".into(),
        summary: "Implemented JWT authentication for the API. Access tokens (15 min) are verified by requireAuth \
                  middleware in src/middleware/auth.ts; refresh tokens rotate on every use and are stored hashed. \
                  The signing secret comes from JWT_SECRET in the environment."
            .into(),
        category: Category::Feature,
        files: vec!["src/middleware/auth.ts".into(), "src/routes/auth.ts".into(), "src/config/env.ts".into()],
        branch: Some("feat/jwt-auth".into()),
        commits: vec!["9fceb02d0ae598e95dc970b74767f19372d61af8".into()],
        tags: vec!["auth".into(), "jwt".into(), "middleware".into()],
        details: Some(comind_core::ContextDetails {
            implementation: Some("Express middleware `requireAuth` reads the Bearer header, verifies with jose, attaches req.user.".into()),
            decisions: vec![comind_core::Decision {
                decision: "Use short-lived access tokens with rotating refresh tokens".into(),
                rationale: Some("limits blast radius of a leaked token without forcing frequent logins".into()),
            }],
            api_changes: vec!["POST /auth/login, POST /auth/refresh, POST /auth/logout".into()],
            limitations: vec!["No role-based authorization yet".into()],
            pending_work: vec!["Protect the /projects routes".into()],
            ..Default::default()
        }),
        repository: Some("https://github.com/acme/api".into()),
    }
}

pub fn share_input(project: &str, draft: ContextDraft) -> ShareContextInput {
    ShareContextInput {
        project_id: project.into(),
        entry: draft,
    }
}

/// An invite with the given role, granting the given projects.
pub async fn invite(state: &AppState, admin: &Principal, projects: &[&str], role: &str) -> String {
    teams::create_invite(
        state,
        admin,
        CreateInviteRequest {
            team: None,
            projects: projects.iter().map(|p| p.to_string()).collect(),
            role: role.into(),
            max_uses: 5,
            expires_in_hours: 24,
        },
    )
    .await
    .expect("invite")
    .code
}
