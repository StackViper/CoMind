//! Events emitted by services after their transaction commits.
//!
//! `BroadcastSink` fans them out in-process to live subscribers (`GET
//! /api/v1/events` and agents waiting on a request). It is per instance: with
//! several replicas, swap in a sink backed by Postgres LISTEN/NOTIFY.

use tokio::sync::broadcast;
use uuid::Uuid;

/// Buffered events per subscriber before it is told it lagged.
const CAPACITY: usize = 1024;

#[derive(Debug, Clone)]
pub enum ContextEvent {
    Created {
        entry_id: Uuid,
        project_id: Uuid,
        team_id: Uuid,
        author_id: Uuid,
    },
    Updated {
        entry_id: Uuid,
        project_id: Uuid,
        team_id: Uuid,
        author_id: Uuid,
        version: i32,
    },
    Deleted {
        entry_id: Uuid,
        project_id: Uuid,
        team_id: Uuid,
    },
    RequestCreated {
        request_id: Uuid,
        team_id: Uuid,
        from_user: Uuid,
        to_user: Uuid,
    },
    RequestUpdated {
        request_id: Uuid,
        team_id: Uuid,
        from_user: Uuid,
        to_user: Uuid,
    },
}

impl ContextEvent {
    /// The user whose action caused the event, when known.
    pub fn actor(&self) -> Option<Uuid> {
        match self {
            ContextEvent::Created { author_id, .. } | ContextEvent::Updated { author_id, .. } => {
                Some(*author_id)
            }
            ContextEvent::Deleted { .. } => None,
            ContextEvent::RequestCreated { from_user, .. } => Some(*from_user),
            ContextEvent::RequestUpdated { to_user, .. } => Some(*to_user),
        }
    }

    pub fn request_id(&self) -> Option<Uuid> {
        match self {
            ContextEvent::RequestCreated { request_id, .. }
            | ContextEvent::RequestUpdated { request_id, .. } => Some(*request_id),
            _ => None,
        }
    }
}

pub trait ContextEventSink: Send + Sync {
    fn publish(&self, event: ContextEvent);

    /// A live feed of events, if this sink supports one.
    fn subscribe(&self) -> Option<broadcast::Receiver<ContextEvent>> {
        None
    }
}

/// Discards events (no live features).
pub struct NoopSink;

impl ContextEventSink for NoopSink {
    fn publish(&self, event: ContextEvent) {
        tracing::debug!(?event, "context event");
    }
}

/// Fans events out to every subscriber of this instance.
pub struct BroadcastSink {
    sender: broadcast::Sender<ContextEvent>,
}

impl BroadcastSink {
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(CAPACITY);
        Self { sender }
    }
}

impl Default for BroadcastSink {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextEventSink for BroadcastSink {
    fn publish(&self, event: ContextEvent) {
        tracing::debug!(?event, "context event");
        // An error only means nobody is listening right now.
        let _ = self.sender.send(event);
    }

    fn subscribe(&self) -> Option<broadcast::Receiver<ContextEvent>> {
        Some(self.sender.subscribe())
    }
}
