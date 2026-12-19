//! Per-session state shared between hooks (files edited, last share prompt).

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::config::{home, write_private};

const MAX_FILES: usize = 500;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    pub started_at: i64,
    pub head_at_start: Option<String>,
    /// Repository-relative files edited in this session, in first-edit order.
    pub edited: Vec<String>,
    /// Files already covered by a share (or a share prompt the agent declined).
    pub handled: Vec<String>,
    pub last_prompt_at: Option<i64>,
    /// HEAD at the time of the last share / prompt; newer commits count as new work.
    pub handled_head: Option<String>,
    pub shares: u32,
}

impl SessionState {
    pub fn record_edit(&mut self, file: String) {
        if !self.edited.contains(&file) && self.edited.len() < MAX_FILES {
            self.edited.push(file);
        }
    }

    pub fn unhandled(&self) -> Vec<String> {
        self.edited
            .iter()
            .filter(|f| !self.handled.contains(f))
            .cloned()
            .collect()
    }

    pub fn mark_handled(&mut self, head: Option<String>) {
        self.handled = self.edited.clone();
        if head.is_some() {
            self.handled_head = head;
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn dir() -> PathBuf {
    home().join("sessions")
}

fn path(session_id: &str) -> PathBuf {
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(100)
        .collect();
    dir().join(format!(
        "{}.json",
        if safe.is_empty() { "default" } else { &safe }
    ))
}

pub fn load(session_id: &str) -> SessionState {
    fs::read(path(session_id))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(session_id: &str, state: &SessionState) {
    if let Ok(bytes) = serde_json::to_vec(state) {
        let _ = write_private(&path(session_id), &bytes);
    }
}

/// Deletes session files older than a week.
pub fn prune() {
    let Ok(entries) = fs::read_dir(dir()) else {
        return;
    };
    let cutoff = SystemTime::now() - Duration::from_secs(7 * 24 * 3600);
    for e in entries.flatten() {
        if e.metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < cutoff)
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_unhandled_files() {
        let mut s = SessionState::default();
        s.record_edit("a".into());
        s.record_edit("b".into());
        s.record_edit("a".into());
        assert_eq!(s.unhandled(), vec!["a", "b"]);
        s.mark_handled(Some("abc".into()));
        assert!(s.unhandled().is_empty());
        s.record_edit("c".into());
        assert_eq!(s.unhandled(), vec!["c"]);
    }
}
