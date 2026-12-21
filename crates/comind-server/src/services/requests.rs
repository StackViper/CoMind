//! Live requests between teammates' agents.
//!
//! A sender's agent asks a teammate's agent something; the recipient (in
//! practice their watcher agent) answers, holds the answer for its owner's
//! approval, or declines. Holding and approving are deliberately separate:
//! an MCP tool can hold an answer, but only the REST decision endpoint (the
//! owner's CLI) can release it.

use std::time::Duration;

use chrono::{DateTime, Utc};
use comind_core::secrets::redact_text;
use comind_core::untrusted::detect_injection;
use comind_core::validate::{clamp_wait, validate_answer, validate_request};
use comind_core::{
    AnswerRequestInput, AuthorRef, DecideRequestInput, ListRequestsInput, RequestBox,
    RequestStatus, RequestTeammateInput, RequestView, limits,
};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;
use uuid::Uuid;

use super::{audit, iso, resolve_project, resolve_team};
use crate::app::AppState;
use crate::auth::Principal;
use crate::db::user_tx;
use crate::error::{AppError, AppResult};
use crate::events::ContextEvent;
use crate::ratelimit::HOUR;

/// Shared select list and joins for requests (a macro so queries stay literal SQL).
macro_rules! request_select {
    () => {
        "select r.id, r.team_id, t.slug as team_slug, r.project_id, p.slug as project_slug,
       r.from_user, fm.handle as from_handle, fu.display_name as from_name,
       r.to_user, tm.handle as to_handle, tu.display_name as to_name,
       r.question, r.context, r.status, r.draft, r.approval_reason, r.answer,
       r.flagged, r.flag_reasons, r.created_at, r.updated_at, r.answered_at
  from comind.agent_requests r
  join comind.teams t on t.id = r.team_id
  left join comind.projects p on p.id = r.project_id
  left join comind.users fu on fu.id = r.from_user
  left join comind.users tu on tu.id = r.to_user
  left join comind.team_members fm on fm.team_id = r.team_id and fm.user_id = r.from_user
  left join comind.team_members tm on tm.team_id = r.team_id and tm.user_id = r.to_user "
    };
}

/// Shown for someone who has left the team: their user row is no longer visible under RLS,
/// but requests they sent or received stay with the other person.
const FORMER_MEMBER: &str = "former teammate";

#[derive(Clone, sqlx::FromRow)]
struct RequestRow {
    id: Uuid,
    team_id: Uuid,
    team_slug: String,
    project_id: Option<Uuid>,
    project_slug: Option<String>,
    from_user: Uuid,
    from_handle: Option<String>,
    from_name: Option<String>,
    to_user: Uuid,
    to_handle: Option<String>,
    to_name: Option<String>,
    question: String,
    context: Option<String>,
    status: String,
    draft: Option<String>,
    approval_reason: Option<String>,
    answer: Option<String>,
    flagged: bool,
    flag_reasons: Vec<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    answered_at: Option<DateTime<Utc>>,
}

impl RequestRow {
    /// The sender never sees a draft or why it is held; only the recipient does.
    fn into_view(self, viewer: Uuid) -> RequestView {
        let recipient = viewer == self.to_user;
        let project = match (self.project_id, self.project_slug) {
            (Some(_), Some(slug)) => Some(format!("{}/{slug}", self.team_slug)),
            _ => None,
        };
        RequestView {
            id: self.id.to_string(),
            team: self.team_slug,
            project,
            from: AuthorRef {
                user_id: self.from_user.to_string(),
                handle: self.from_handle,
                display_name: self.from_name.unwrap_or_else(|| FORMER_MEMBER.into()),
            },
            to: AuthorRef {
                user_id: self.to_user.to_string(),
                handle: self.to_handle,
                display_name: self.to_name.unwrap_or_else(|| FORMER_MEMBER.into()),
            },
            question: self.question,
            context: self.context,
            status: RequestStatus::parse(&self.status),
            answer: self.answer,
            draft: self.draft.filter(|_| recipient),
            approval_reason: self.approval_reason.filter(|_| recipient),
            flagged: self.flagged,
            flag_reasons: self.flag_reasons,
            created_at: iso(self.created_at),
            updated_at: iso(self.updated_at),
            answered_at: self.answered_at.map(iso),
        }
    }
}

fn parse_id(id: &str) -> AppResult<Uuid> {
    Uuid::parse_str(id.trim()).map_err(|_| AppError::bad_request("request_id must be a UUID"))
}

/// Redacts secrets and returns `(text, redactions, injection labels)`.
fn scrub(text: &str) -> (String, u32, Vec<String>) {
    let (clean, report) = redact_text(text);
    let flags = detect_injection(&clean);
    (clean, report.count, flags)
}

async fn load(state: &AppState, p: &Principal, id: Uuid) -> AppResult<(RequestRow, RequestView)> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let row: Option<RequestRow> = sqlx::query_as(concat!(request_select!(), "where r.id = $1"))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    let row = row.ok_or_else(|| AppError::NotFound("request not found".into()))?;
    Ok((row.clone(), row.into_view(p.user_id)))
}

/// One request as the caller may see it.
pub async fn get(state: &AppState, p: &Principal, id: &str) -> AppResult<RequestView> {
    Ok(load(state, p, parse_id(id)?).await?.1)
}

/// Sends a request to a teammate and waits up to `wait_seconds` for a final answer.
pub async fn create(
    state: &AppState,
    p: &Principal,
    input: RequestTeammateInput,
) -> AppResult<RequestView> {
    let valid = validate_request(&input)?;
    state.limiter.check(
        &format!("request:{}", p.agent_id),
        state.config.limits.request_per_hour,
        HOUR,
    )?;
    let (question, q_redactions, mut flags) = scrub(&valid.question);
    let (context, c_redactions, c_flags) = match &valid.context {
        Some(c) => {
            let (text, n, f) = scrub(c);
            (Some(text), n, f)
        }
        None => (None, 0, Vec::new()),
    };
    flags.extend(c_flags);
    flags.sort();
    flags.dedup();

    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let (team_id, project_id) = match input.project_id.as_deref() {
        Some(r) => {
            let project = resolve_project(&mut tx, p, r, true).await?;
            (project.team_id, Some(project.id))
        }
        None => (resolve_team(&mut tx, p.user_id, None).await?.id, None),
    };
    let target: Option<(Uuid,)> = sqlx::query_as(
        "select user_id from comind.team_members where team_id = $1 and handle = $2",
    )
    .bind(team_id)
    .bind(&valid.teammate)
    .fetch_optional(&mut *tx)
    .await?;
    let (to_user,) = target.ok_or_else(|| {
        AppError::NotFound(format!(
            "no teammate @{} in this team; call list_teammates for handles",
            valid.teammate
        ))
    })?;
    if to_user == p.user_id {
        return Err(AppError::bad_request(
            "you cannot send a request to yourself",
        ));
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "insert into comind.agent_requests
           (team_id, project_id, from_user, from_agent, to_user, question, context,
            redaction_count, flagged, flag_reasons)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         returning id",
    )
    .bind(team_id)
    .bind(project_id)
    .bind(p.user_id)
    .bind(p.agent_id)
    .bind(to_user)
    .bind(&question)
    .bind(&context)
    .bind((q_redactions + c_redactions) as i32)
    .bind(!flags.is_empty())
    .bind(&flags)
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut tx,
        Some(team_id),
        Some(p.user_id),
        Some(p.agent_id),
        "request.created",
        Some("agent_request"),
        Some(id),
        json!({"to": to_user, "flagged": !flags.is_empty(), "redactions": q_redactions + c_redactions}),
    )
    .await?;
    tx.commit().await?;

    // Subscribe before announcing, so an instant answer cannot slip past the wait.
    let receiver = state.events.subscribe();
    state.events.publish(ContextEvent::RequestCreated {
        request_id: id,
        team_id,
        from_user: p.user_id,
        to_user,
    });
    wait_with(state, p, id, valid.wait_seconds, receiver).await
}

/// Returns the request once it is final, or as it stands after `wait_seconds`.
pub async fn wait(
    state: &AppState,
    p: &Principal,
    id: &str,
    wait_seconds: Option<u32>,
) -> AppResult<RequestView> {
    let id = parse_id(id)?;
    let receiver = state.events.subscribe();
    wait_with(state, p, id, clamp_wait(wait_seconds, 0), receiver).await
}

async fn wait_with(
    state: &AppState,
    p: &Principal,
    id: Uuid,
    wait_seconds: u32,
    receiver: Option<tokio::sync::broadcast::Receiver<ContextEvent>>,
) -> AppResult<RequestView> {
    let view = load(state, p, id).await?.1;
    let Some(mut receiver) = receiver else {
        return Ok(view);
    };
    if view.status.is_final() || wait_seconds == 0 {
        return Ok(view);
    }
    let deadline = Instant::now() + Duration::from_secs(wait_seconds.into());
    loop {
        match tokio::time::timeout_at(deadline, receiver.recv()).await {
            Err(_) => return Ok(load(state, p, id).await?.1),
            Ok(Ok(event)) if event.request_id() == Some(id) => {
                let current = load(state, p, id).await?.1;
                if current.status.is_final() {
                    return Ok(current);
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(RecvError::Lagged(_))) => {
                let current = load(state, p, id).await?.1;
                if current.status.is_final() {
                    return Ok(current);
                }
            }
            Ok(Err(RecvError::Closed)) => return Ok(load(state, p, id).await?.1),
        }
    }
}

/// The recipient's agent answers, holds the answer for approval, or declines.
/// An answer already held for approval can only be released by `decide`.
pub async fn answer(
    state: &AppState,
    p: &Principal,
    input: AnswerRequestInput,
) -> AppResult<RequestView> {
    let id = parse_id(&input.request_id)?;
    let (text, reason) = validate_answer(&input)?;
    let (row, _) = load(state, p, id).await?;
    if row.to_user != p.user_id {
        return Err(AppError::Forbidden(
            "only the recipient can answer a request".into(),
        ));
    }
    match RequestStatus::parse(&row.status) {
        RequestStatus::Open => {}
        RequestStatus::PendingApproval => {
            return Err(AppError::Conflict(
                "this answer is waiting for your owner's approval; only they can release it".into(),
            ));
        }
        _ => return Err(AppError::Conflict("this request is already closed".into())),
    }
    let (text, redactions, flags) = scrub(&text);
    let (status, draft, answer) = if input.decline {
        (RequestStatus::Declined, None, Some(text))
    } else if input.needs_approval {
        (RequestStatus::PendingApproval, Some(text), None)
    } else {
        (RequestStatus::Answered, None, Some(text))
    };
    let answer_flags: Vec<String> = flags.into_iter().map(|f| format!("answer:{f}")).collect();
    update(
        state,
        p,
        &row,
        status,
        draft,
        reason.filter(|_| input.needs_approval),
        answer,
        redactions,
        &answer_flags,
        "request.answered",
    )
    .await
}

/// The owner approves (optionally with an edited answer) or denies a held answer.
pub async fn decide(
    state: &AppState,
    p: &Principal,
    id: &str,
    input: DecideRequestInput,
) -> AppResult<RequestView> {
    let id = parse_id(id)?;
    let (row, _) = load(state, p, id).await?;
    if row.to_user != p.user_id {
        return Err(AppError::Forbidden("only the recipient can decide".into()));
    }
    if RequestStatus::parse(&row.status) != RequestStatus::PendingApproval {
        return Err(AppError::Conflict(
            "this request is not waiting for approval".into(),
        ));
    }
    let message = input
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    if let Some(m) = &message
        && m.chars().count() > limits::REQUEST_ANSWER
    {
        return Err(AppError::bad_request("message is too long"));
    }
    let (status, text) = if input.approve {
        (
            RequestStatus::Answered,
            message.or_else(|| row.draft.clone()).unwrap_or_default(),
        )
    } else {
        (
            RequestStatus::Declined,
            message.unwrap_or_else(|| {
                format!(
                    "@{} declined to share this.",
                    row.to_handle.clone().unwrap_or_default()
                )
            }),
        )
    };
    let (text, redactions, flags) = scrub(&text);
    let answer_flags: Vec<String> = flags.into_iter().map(|f| format!("answer:{f}")).collect();
    update(
        state,
        p,
        &row,
        status,
        None,
        None,
        Some(text),
        redactions,
        &answer_flags,
        if input.approve {
            "request.approved"
        } else {
            "request.denied"
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn update(
    state: &AppState,
    p: &Principal,
    row: &RequestRow,
    status: RequestStatus,
    draft: Option<String>,
    approval_reason: Option<String>,
    answer: Option<String>,
    redactions: u32,
    answer_flags: &[String],
    action: &str,
) -> AppResult<RequestView> {
    let mut flag_reasons = row.flag_reasons.clone();
    for f in answer_flags {
        if !flag_reasons.contains(f) {
            flag_reasons.push(f.clone());
        }
    }
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let updated = sqlx::query(
        "update comind.agent_requests
            set status = $2, draft = $3, approval_reason = $4, answer = $5,
                answered_by_agent = $6,
                answered_at = case when $2 in ('answered', 'declined') then now() else answered_at end,
                redaction_count = redaction_count + $7, flagged = $8, flag_reasons = $9
          where id = $1 and status = $10",
    )
    .bind(row.id)
    .bind(status.as_str())
    .bind(&draft)
    .bind(&approval_reason)
    .bind(&answer)
    .bind(p.agent_id)
    .bind(redactions as i32)
    .bind(!flag_reasons.is_empty())
    .bind(&flag_reasons)
    .bind(&row.status)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "the request changed meanwhile; check it again".into(),
        ));
    }
    audit(
        &mut tx,
        Some(row.team_id),
        Some(p.user_id),
        Some(p.agent_id),
        action,
        Some("agent_request"),
        Some(row.id),
        json!({"status": status.as_str(), "redactions": redactions}),
    )
    .await?;
    tx.commit().await?;
    state.events.publish(ContextEvent::RequestUpdated {
        request_id: row.id,
        team_id: row.team_id,
        from_user: row.from_user,
        to_user: row.to_user,
    });
    Ok(load(state, p, row.id).await?.1)
}

/// The caller's inbox (requests to them) or sent requests, newest first.
pub async fn list(
    state: &AppState,
    p: &Principal,
    input: &ListRequestsInput,
) -> AppResult<Vec<RequestView>> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let sql = match input.r#box {
        RequestBox::Inbox => concat!(
            request_select!(),
            "where r.to_user = $1 and ($2::text is null or r.status = $2) order by r.created_at desc limit $3"
        ),
        RequestBox::Sent => concat!(
            request_select!(),
            "where r.from_user = $1 and ($2::text is null or r.status = $2) order by r.created_at desc limit $3"
        ),
    };
    let rows: Vec<RequestRow> = sqlx::query_as(sql)
        .bind(p.user_id)
        .bind(input.status.map(RequestStatus::as_str))
        .bind(i64::from(input.limit.unwrap_or(20).clamp(1, 50)))
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(rows.into_iter().map(|r| r.into_view(p.user_id)).collect())
}
