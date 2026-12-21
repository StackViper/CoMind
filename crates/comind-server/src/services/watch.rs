//! The live event stream behind `GET /api/v1/events`.
//!
//! Events on the bus carry only ids. Before an event reaches a subscriber it
//! is loaded again as that subscriber, under row-level security, so a stream
//! never reveals more than the caller could read with a normal request: a
//! teammate removed from a project stops receiving its events at once.

use std::time::Duration;

use comind_core::ContextEntryView;
use comind_core::RequestView;
use serde::Serialize;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;
use uuid::Uuid;

use super::{EntryRow, requests, resolve_project};
use crate::app::AppState;
use crate::auth::Principal;
use crate::db::user_tx;
use crate::error::{AppError, AppResult};
use crate::events::ContextEvent;
use crate::{entry_columns, entry_joins};

/// A stream ends after this long; clients reconnect, which re-checks the token.
const MAX_STREAM: Duration = Duration::from_secs(30 * 60);
/// How often an idle stream checks that its token is still valid.
const TOKEN_RECHECK: Duration = Duration::from_secs(60);

/// What a subscriber asked to receive.
#[derive(Debug, Clone)]
pub struct WatchFilter {
    pub project_id: Option<Uuid>,
    pub include_mine: bool,
    pub requests_only: bool,
}

impl WatchFilter {
    pub async fn resolve(
        state: &AppState,
        p: &Principal,
        project_ref: Option<&str>,
        include_mine: bool,
        requests_only: bool,
    ) -> AppResult<WatchFilter> {
        let project_id = match project_ref {
            Some(r) => {
                let mut tx = user_tx(&state.pool, p.user_id).await?;
                let project = resolve_project(&mut tx, p, r, true).await?;
                tx.commit().await?;
                Some(project.id)
            }
            None => None,
        };
        Ok(WatchFilter {
            project_id,
            include_mine,
            requests_only,
        })
    }
}

/// One event as delivered to a subscriber.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WatchEvent {
    ContextCreated {
        entry: Box<ContextEntryView>,
    },
    ContextUpdated {
        entry: Box<ContextEntryView>,
    },
    ContextDeleted {
        entry_id: String,
        project_id: String,
    },
    RequestCreated {
        request: Box<RequestView>,
    },
    RequestUpdated {
        request: Box<RequestView>,
    },
    /// Events were dropped because this subscriber fell behind; resync with a list call.
    Lagged {
        missed: u64,
    },
    /// The stream is closing on schedule; reconnect.
    Reconnect,
}

impl WatchEvent {
    /// SSE event name: `context`, `request` or `control`.
    pub fn channel(&self) -> &'static str {
        match self {
            WatchEvent::ContextCreated { .. }
            | WatchEvent::ContextUpdated { .. }
            | WatchEvent::ContextDeleted { .. } => "context",
            WatchEvent::RequestCreated { .. } | WatchEvent::RequestUpdated { .. } => "request",
            WatchEvent::Lagged { .. } | WatchEvent::Reconnect => "control",
        }
    }
}

/// A subscriber's position in the event bus.
pub struct Watcher {
    state: AppState,
    principal: Principal,
    filter: WatchFilter,
    receiver: Receiver<ContextEvent>,
    closes_at: Instant,
    closed: bool,
}

impl Watcher {
    pub fn open(state: AppState, principal: Principal, filter: WatchFilter) -> AppResult<Watcher> {
        let receiver = state.events.subscribe().ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!("this server has no live event feed"))
        })?;
        Ok(Watcher {
            state,
            principal,
            filter,
            receiver,
            closes_at: Instant::now() + MAX_STREAM,
            closed: false,
        })
    }

    /// Waits for the next event this subscriber may see. `None` ends the stream.
    pub async fn next(&mut self) -> Option<WatchEvent> {
        if self.closed {
            return None;
        }
        loop {
            let now = Instant::now();
            if now >= self.closes_at {
                self.closed = true;
                return Some(WatchEvent::Reconnect);
            }
            let wake = (now + TOKEN_RECHECK).min(self.closes_at);
            match tokio::time::timeout_at(wake, self.receiver.recv()).await {
                Err(_) => {
                    if !self.token_valid().await {
                        return None;
                    }
                }
                Ok(Ok(event)) => match self.authorize(&event).await {
                    Ok(Some(visible)) => return Some(visible),
                    Ok(None) => {}
                    Err(e) => tracing::warn!(error = %e, "dropping event for subscriber"),
                },
                Ok(Err(RecvError::Lagged(missed))) => return Some(WatchEvent::Lagged { missed }),
                Ok(Err(RecvError::Closed)) => return None,
            }
        }
    }

    async fn token_valid(&self) -> bool {
        let row: Result<Option<(Uuid,)>, sqlx::Error> =
            sqlx::query_as("select id from comind.agents where id = $1 and revoked_at is null")
                .bind(self.principal.agent_id)
                .fetch_optional(&self.state.pool)
                .await;
        // A database blip should not drop every stream; only a confirmed revocation does.
        !matches!(row, Ok(None))
    }

    /// Reloads the event's subject as the subscriber. `None` when they may not see it or did not ask for it.
    async fn authorize(&self, event: &ContextEvent) -> AppResult<Option<WatchEvent>> {
        let me = self.principal.user_id;
        if !self.filter.include_mine && event.actor() == Some(me) {
            return Ok(None);
        }
        match event {
            ContextEvent::RequestCreated {
                request_id,
                to_user,
                ..
            } => {
                // Only the recipient is told about a new request.
                if *to_user != me {
                    return Ok(None);
                }
                let request =
                    requests::get(&self.state, &self.principal, &request_id.to_string()).await?;
                Ok(Some(WatchEvent::RequestCreated {
                    request: Box::new(request),
                }))
            }
            ContextEvent::RequestUpdated {
                request_id,
                from_user,
                to_user,
                ..
            } => {
                if *from_user != me && *to_user != me {
                    return Ok(None);
                }
                let request =
                    requests::get(&self.state, &self.principal, &request_id.to_string()).await?;
                Ok(Some(WatchEvent::RequestUpdated {
                    request: Box::new(request),
                }))
            }
            _ if self.filter.requests_only => Ok(None),
            ContextEvent::Created {
                entry_id,
                project_id,
                ..
            }
            | ContextEvent::Updated {
                entry_id,
                project_id,
                ..
            } => {
                if self.filter.project_id.is_some_and(|p| p != *project_id) {
                    return Ok(None);
                }
                let Some(entry) = self.entry(*entry_id).await? else {
                    return Ok(None);
                };
                let entry = Box::new(entry);
                Ok(Some(match event {
                    ContextEvent::Created { .. } => WatchEvent::ContextCreated { entry },
                    _ => WatchEvent::ContextUpdated { entry },
                }))
            }
            ContextEvent::Deleted {
                entry_id,
                project_id,
                ..
            } => {
                if self.filter.project_id.is_some_and(|p| p != *project_id) {
                    return Ok(None);
                }
                if !self.is_project_member(*project_id).await? {
                    return Ok(None);
                }
                Ok(Some(WatchEvent::ContextDeleted {
                    entry_id: entry_id.to_string(),
                    project_id: project_id.to_string(),
                }))
            }
        }
    }

    async fn entry(&self, id: Uuid) -> AppResult<Option<ContextEntryView>> {
        let mut tx = user_tx(&self.state.pool, self.principal.user_id).await?;
        let row: Option<EntryRow> = sqlx::query_as(concat!(
            "select ",
            entry_columns!(),
            entry_joins!(),
            "where e.id = $1 and e.deleted_at is null"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(row.map(EntryRow::into_view))
    }

    async fn is_project_member(&self, project_id: Uuid) -> AppResult<bool> {
        let mut tx = user_tx(&self.state.pool, self.principal.user_id).await?;
        let (member,): (bool,) = sqlx::query_as("select comind.is_project_member($1)")
            .bind(project_id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(member)
    }
}
