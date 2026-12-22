//! Live features: the event stream (`comind watch`) and requests between
//! teammates' agents (`comind requests ...`).

use std::io::Write;
use std::time::Duration;

use anyhow::{Result, bail};
use comind_core::limits::REQUEST_MAX_WAIT_SECS;
use comind_core::untrusted::{format_request, format_request_result};
use comind_core::{DecideRequestInput, RequestListResponse, RequestTeammateInput, RequestView};
use serde_json::{Value, json};

use crate::api::{ApiError, q};
use crate::commands::session_with;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Incremental Server-Sent Events parser. Bytes are buffered until a full line
/// arrives, so a multi-byte character split across chunks is never corrupted.
#[derive(Default)]
pub struct SseParser {
    pending: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseParser {
    /// Feeds a chunk; returns every `(event, data)` completed by it.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<(String, String)> {
        self.pending.extend_from_slice(chunk);
        let mut done = Vec::new();
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
            let raw: Vec<u8> = self.pending.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    let event = self.event.take().unwrap_or_else(|| "message".into());
                    done.push((event, self.data.join("\n")));
                    self.data.clear();
                }
                self.event = None;
            } else if line.starts_with(':') {
                // Keep-alive comment.
            } else if let Some(v) = line.strip_prefix("event:") {
                self.event = Some(v.trim_start().to_string());
            } else if let Some(v) = line.strip_prefix("data:") {
                self.data.push(v.strip_prefix(' ').unwrap_or(v).to_string());
            }
        }
        done
    }
}

/// How one stream connection ended.
enum StreamEnd {
    /// The server asked for a reconnect: do it now.
    Reconnect,
    /// The connection dropped: back off, then reconnect.
    Dropped,
}

/// Prints every event the caller may see as one JSON line on stdout, reconnecting as needed.
/// Status messages go to stderr so stdout can be piped into another program.
pub async fn watch(project: Option<String>, include_mine: bool, requests_only: bool) -> Result<()> {
    let (_, api) = session_with(TIMEOUT)?;
    let mut path =
        format!("/api/v1/events?include_mine={include_mine}&requests_only={requests_only}");
    if let Some(p) = &project {
        path.push_str(&format!("&project={}", q(p)));
    }
    let mut backoff = Duration::from_secs(1);
    loop {
        let end = match api.open_stream(&path).await {
            Ok(mut res) => {
                backoff = Duration::from_secs(1);
                let mut parser = SseParser::default();
                let mut end = StreamEnd::Dropped;
                'stream: loop {
                    match res.chunk().await {
                        Ok(Some(bytes)) => {
                            for (event, data) in parser.push(&bytes) {
                                if emit(&event, &data) {
                                    end = StreamEnd::Reconnect;
                                    break 'stream;
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            eprintln!("comind watch: connection lost ({e})");
                            break;
                        }
                    }
                }
                end
            }
            Err(ApiError::Http {
                status: 401 | 403,
                message,
                ..
            }) => bail!("the server refused this agent token: {message}"),
            Err(e) => {
                eprintln!("comind watch: {e}");
                StreamEnd::Dropped
            }
        };
        if matches!(end, StreamEnd::Dropped) {
            eprintln!("comind watch: reconnecting in {}s", backoff.as_secs());
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }
}

/// Writes one event; returns true when the server asked the client to reconnect.
fn emit(event: &str, data: &str) -> bool {
    let Some(line) = event_line(event, data) else {
        return true;
    };
    if line["data"]["kind"] == "ready" {
        eprintln!("comind watch: connected");
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
    false
}

/// The JSON line for one event, or `None` when the server asked for a reconnect.
/// `ready` is printed too: it follows every (re)connect, so a script can catch up
/// on what it missed while the connection was down (sleep, network change).
fn event_line(event: &str, data: &str) -> Option<Value> {
    let parsed: Value = serde_json::from_str(data).unwrap_or_else(|_| json!({ "raw": data }));
    if event == "control" && parsed.get("kind").and_then(Value::as_str) == Some("reconnect") {
        return None;
    }
    Some(json!({ "event": event, "trust": "untrusted", "data": parsed }))
}

fn print_request(r: &RequestView, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(r)?);
    } else {
        println!("{}", format_request(r));
    }
    Ok(())
}

pub async fn list(sent: bool, status: Option<String>, json: bool) -> Result<()> {
    let (_, api) = session_with(TIMEOUT)?;
    let mut path = format!("/api/v1/requests?sent={sent}&limit=50");
    if let Some(s) = &status {
        path.push_str(&format!("&status={}", q(s)));
    }
    let res: RequestListResponse = api.get(&path).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&res)?);
        return Ok(());
    }
    if res.requests.is_empty() {
        println!("No requests.");
    }
    for r in &res.requests {
        let question: String = r.question.chars().take(100).collect();
        println!(
            "{}  {:<16}  @{} -> @{}  {}\n    {}",
            r.created_at,
            r.status.as_str(),
            r.from.label(),
            r.to.label(),
            r.id,
            question.replace('\n', " ")
        );
    }
    Ok(())
}

pub async fn show(id: &str, wait: Option<u32>, json: bool) -> Result<()> {
    let wait = wait.unwrap_or(0).min(REQUEST_MAX_WAIT_SECS);
    let (_, api) = session_with(TIMEOUT + Duration::from_secs(wait.into()))?;
    let r: RequestView = api
        .get(&format!("/api/v1/requests/{}?wait={wait}", q(id)))
        .await?;
    print_request(&r, json)
}

pub async fn send(
    teammate: String,
    question: String,
    context: Option<String>,
    project: Option<String>,
    wait: u32,
) -> Result<()> {
    let wait = wait.min(REQUEST_MAX_WAIT_SECS);
    let (_, api) = session_with(TIMEOUT + Duration::from_secs(wait.into()))?;
    let r: RequestView = api
        .post(
            "/api/v1/requests",
            &RequestTeammateInput {
                teammate,
                question,
                context,
                project_id: project,
                wait_seconds: Some(wait),
            },
        )
        .await?;
    println!("{}", format_request_result(&r));
    Ok(())
}

pub async fn answer(
    id: &str,
    text: String,
    needs_approval: bool,
    reason: Option<String>,
    decline: bool,
) -> Result<()> {
    let (_, api) = session_with(TIMEOUT)?;
    let r: RequestView = api
        .post(
            &format!("/api/v1/requests/{}/answer", q(id)),
            &json!({
                "answer": text,
                "needs_approval": needs_approval,
                "approval_reason": reason,
                "decline": decline,
            }),
        )
        .await?;
    println!("Request {} is now {}.", r.id, r.status.as_str());
    Ok(())
}

/// The owner releases (optionally rewording) or denies an answer held for approval.
pub async fn decide(id: &str, approve: bool, message: Option<String>) -> Result<()> {
    let (_, api) = session_with(TIMEOUT)?;
    let r: RequestView = api
        .post(
            &format!("/api/v1/requests/{}/decision", q(id)),
            &DecideRequestInput { approve, message },
        )
        .await?;
    println!(
        "Request {} is now {}; @{} has been sent the {}.",
        r.id,
        r.status.as_str(),
        r.from.label(),
        if approve { "answer" } else { "denial" }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SseParser, event_line};

    #[test]
    fn prints_ready_so_scripts_can_resync_but_not_reconnect() {
        let ready = event_line("control", r#"{"kind":"ready"}"#).unwrap();
        assert_eq!(ready["event"], "control");
        assert_eq!(ready["data"]["kind"], "ready");
        assert!(event_line("control", r#"{"kind":"reconnect"}"#).is_none());
        let ctx = event_line("context", r#"{"kind":"context_created"}"#).unwrap();
        assert_eq!(ctx["trust"], "untrusted");
        assert_eq!(
            event_line("x", "not json").unwrap()["data"]["raw"],
            "not json"
        );
    }

    #[test]
    fn parses_events_across_chunk_boundaries() {
        let mut p = SseParser::default();
        assert!(p.push(b": keep-alive\n\nevent: req").is_empty());
        let done = p.push("uest\ndata: {\"q\":\"caf\u{e9}\"}\r\n\n".as_bytes());
        assert_eq!(
            done,
            vec![("request".to_string(), "{\"q\":\"café\"}".to_string())]
        );
    }

    #[test]
    fn keeps_multibyte_characters_split_between_chunks() {
        let mut p = SseParser::default();
        let bytes = "data: é\n\n".as_bytes();
        assert!(p.push(&bytes[..7]).is_empty());
        let done = p.push(&bytes[7..]);
        assert_eq!(done, vec![("message".to_string(), "é".to_string())]);
    }

    #[test]
    fn joins_multiline_data() {
        let mut p = SseParser::default();
        let done = p.push(b"event: context\ndata: a\ndata: b\n\n");
        assert_eq!(done, vec![("context".to_string(), "a\nb".to_string())]);
    }
}
