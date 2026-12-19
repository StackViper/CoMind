//! REST API used by the CLI and hooks (`/api/v1/...`) plus a human-readable invite page.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::{Extension, Json};
use comind_core::{
    AddProjectMemberRequest, AskTeammateInput, AskTeammateResult, AuthResponse,
    ContextListResponse, CreateInviteRequest, CreateProjectRequest, CreateTeamRequest,
    DigestResult, HealthResponse, HintsResult, InviteView, JoinTeamRequest, ListTeammatesResult,
    MeResponse, ProjectRef, ProjectsResponse, ShareContextInput, ShareContextResult,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{ClientIp, Principal, authenticate, bearer, secure_eq};
use crate::error::{AppError, AppResult};
use crate::ratelimit::HOUR;
use crate::services::{context, projects, teams};

fn body<T>(payload: Result<Json<T>, JsonRejection>) -> AppResult<T> {
    payload
        .map(|Json(v)| v)
        .map_err(|e| AppError::bad_request(format!("invalid JSON body: {}", e.body_text())))
}

pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    })
}

pub async fn create_team(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    payload: Result<Json<CreateTeamRequest>, JsonRejection>,
) -> AppResult<(StatusCode, Json<AuthResponse>)> {
    state.limiter.check(
        &format!("team-create:{ip}"),
        state.config.limits.team_create_per_hour_per_ip,
        HOUR,
    )?;
    if let Some(expected) = &state.config.team_creation_token {
        let given = headers
            .get("x-comind-team-creation-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !secure_eq(given, expected) {
            return Err(AppError::Forbidden(
                "this server requires a team-creation token (--creation-token)".into(),
            ));
        }
    }
    let res = teams::create_team(&state, body(payload)?).await?;
    Ok((StatusCode::CREATED, Json(res)))
}

pub async fn join(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    payload: Result<Json<JoinTeamRequest>, JsonRejection>,
) -> AppResult<Json<AuthResponse>> {
    state.limiter.check(
        &format!("join:{ip}"),
        state.config.limits.join_per_hour_per_ip,
        HOUR,
    )?;
    let existing = match bearer(&headers) {
        Some(token) => Some(authenticate(&state, token).await?),
        None => None,
    };
    Ok(Json(
        teams::join_team(&state, body(payload)?, existing).await?,
    ))
}

pub async fn me(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
) -> AppResult<Json<MeResponse>> {
    Ok(Json(teams::me(&state, &p).await?))
}

pub async fn revoke_agent(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
) -> AppResult<StatusCode> {
    teams::revoke_agent(&state, &p).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct TeamQuery {
    team: Option<String>,
}

/// `DELETE /api/v1/members/{handle}?team=<slug>`: remove a teammate (owners/admins).
pub async fn remove_member(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    Path(handle): Path<String>,
    Query(q): Query<TeamQuery>,
) -> AppResult<StatusCode> {
    teams::remove_member(&state, &p, q.team.as_deref(), &handle).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn create_invite(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    payload: Result<Json<CreateInviteRequest>, JsonRejection>,
) -> AppResult<(StatusCode, Json<InviteView>)> {
    Ok((
        StatusCode::CREATED,
        Json(teams::create_invite(&state, &p, body(payload)?).await?),
    ))
}

pub async fn list_projects(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
) -> AppResult<Json<ProjectsResponse>> {
    Ok(Json(ProjectsResponse {
        projects: projects::list(&state, &p).await?,
    }))
}

pub async fn create_project(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    payload: Result<Json<CreateProjectRequest>, JsonRejection>,
) -> AppResult<(StatusCode, Json<ProjectRef>)> {
    Ok((
        StatusCode::CREATED,
        Json(projects::create(&state, &p, body(payload)?).await?),
    ))
}

pub async fn add_project_member(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    payload: Result<Json<AddProjectMemberRequest>, JsonRejection>,
) -> AppResult<Json<ProjectRef>> {
    Ok(Json(
        projects::add_member(&state, &p, body(payload)?).await?,
    ))
}

#[derive(Deserialize)]
pub struct ProjectQuery {
    project: String,
}

pub async fn digest(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    Query(q): Query<ProjectQuery>,
) -> AppResult<Json<DigestResult>> {
    Ok(Json(context::digest(&state, &p, &q.project).await?))
}

#[derive(Deserialize)]
pub struct HintsQuery {
    project: String,
    terms: String,
}

pub async fn hints(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    Query(q): Query<HintsQuery>,
) -> AppResult<Json<HintsResult>> {
    if q.terms.len() > 600 {
        return Err(AppError::bad_request("too many terms"));
    }
    let terms: Vec<String> = q
        .terms
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .take(12)
        .collect();
    Ok(Json(context::hints(&state, &p, &q.project, &terms).await?))
}

pub async fn share(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    payload: Result<Json<ShareContextInput>, JsonRejection>,
) -> AppResult<Json<ShareContextResult>> {
    Ok(Json(context::share(&state, &p, body(payload)?).await?))
}

pub async fn ask(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    payload: Result<Json<AskTeammateInput>, JsonRejection>,
) -> AppResult<Json<AskTeammateResult>> {
    Ok(Json(context::ask(&state, &p, body(payload)?).await?))
}

#[derive(Deserialize)]
pub struct TeammatesQuery {
    project: Option<String>,
}

pub async fn teammates(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    Query(q): Query<TeammatesQuery>,
) -> AppResult<Json<ListTeammatesResult>> {
    Ok(Json(
        context::teammates(&state, &p, q.project.as_deref()).await?,
    ))
}

#[derive(Deserialize)]
pub struct ListQuery {
    project: Option<String>,
    #[serde(default)]
    mine: bool,
    limit: Option<i64>,
}

pub async fn list_context(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<ContextListResponse>> {
    let entries = context::list(
        &state,
        &p,
        q.project.as_deref(),
        q.mine,
        q.limit.unwrap_or(20),
    )
    .await?;
    Ok(Json(ContextListResponse { entries }))
}

pub async fn delete_context(
    State(state): State<AppState>,
    Extension(p): Extension<Principal>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    context::delete(&state, &p, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Landing page for invite links: tells the human what to run. Reveals nothing beyond the code in the URL.
pub async fn join_page(State(state): State<AppState>, Path(code): Path<String>) -> Response {
    let code: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(20)
        .collect();
    let url = format!("{}/join/{code}", state.config.public_url);
    let html = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>Join a CoMind team</title>\
         <body style='font-family:system-ui;max-width:40rem;margin:3rem auto;padding:0 1rem;line-height:1.5'>\
         <h1>Join a CoMind team</h1>\
         <p>CoMind lets your team's coding agents share project context. To join, install the plugin in Claude Code:</p>\
         <pre>/plugin marketplace add StackViper/CoMind\n/plugin install comind@comind</pre>\
         <p>then run, inside Claude Code:</p><pre>/comind:join {url} Your Name</pre>\
         <p>or in a terminal:</p><pre>comind join {url} --name \"Your Name\"</pre></body>"
    );
    ([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response()
}
