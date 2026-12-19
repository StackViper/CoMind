//! Extension point for real-time features (WebSocket push, notifications,
//! background workers). Services emit events; the MVP sink discards them.

use uuid::Uuid;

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
}

pub trait ContextEventSink: Send + Sync {
    fn publish(&self, event: ContextEvent);
}

/// Default sink: asynchronous context sharing needs no push channel.
pub struct NoopSink;

impl ContextEventSink for NoopSink {
    fn publish(&self, event: ContextEvent) {
        tracing::debug!(?event, "context event");
    }
}
