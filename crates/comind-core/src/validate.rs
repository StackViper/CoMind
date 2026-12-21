//! Input normalisation and validation. Every limit is enforced on the server;
//! the client runs the same checks to fail fast before a network round trip.

use std::sync::LazyLock;

use regex::Regex;

use crate::limits;
use crate::types::{
    AnswerRequestInput, AskQuery, ContextDetails, ContextDraft, Decision, RequestTeammateInput,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: {message}")]
pub struct ValidationError {
    pub field: String,
    pub message: String,
}

impl ValidationError {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

static SLUG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$").unwrap());
static PROJECT_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[a-z0-9][a-z0-9-]{0,63}(?:/[a-z0-9][a-z0-9-]{0,63})?|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$",
    )
    .unwrap()
});
static COMMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f]{7,64}$").unwrap());
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]+$").unwrap());

/// Removes control characters (keeping newline and tab) and trims.
pub fn clean_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect::<String>()
        .trim()
        .to_string()
}

fn required(field: &str, value: &str, max: usize) -> Result<String, ValidationError> {
    let v = clean_text(value);
    if v.is_empty() {
        return Err(ValidationError::new(field, "must not be empty"));
    }
    if v.chars().count() > max {
        return Err(ValidationError::new(
            field,
            format!("must be at most {max} characters"),
        ));
    }
    Ok(v)
}

fn optional(
    field: &str,
    value: Option<&str>,
    max: usize,
) -> Result<Option<String>, ValidationError> {
    match value.map(clean_text) {
        None => Ok(None),
        Some(v) if v.is_empty() => Ok(None),
        Some(v) if v.chars().count() > max => Err(ValidationError::new(
            field,
            format!("must be at most {max} characters"),
        )),
        Some(v) => Ok(Some(v)),
    }
}

fn list(
    field: &str,
    items: &[String],
    max_items: usize,
    max_len: usize,
) -> Result<Vec<String>, ValidationError> {
    if items.len() > max_items {
        return Err(ValidationError::new(
            field,
            format!("at most {max_items} items"),
        ));
    }
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let v = clean_text(item);
        if v.is_empty() {
            continue;
        }
        if v.chars().count() > max_len {
            return Err(ValidationError::new(
                format!("{field}[{i}]"),
                format!("must be at most {max_len} characters"),
            ));
        }
        if !out.contains(&v) {
            out.push(v);
        }
    }
    Ok(out)
}

pub fn is_slug(s: &str) -> bool {
    SLUG.is_match(s)
}

pub fn validate_slug(field: &str, s: &str) -> Result<String, ValidationError> {
    let v = s.trim().to_lowercase();
    if is_slug(&v) {
        Ok(v)
    } else {
        Err(ValidationError::new(
            field,
            "use 1-64 lowercase letters, digits and dashes",
        ))
    }
}

/// Derives a slug from a human name: "Acme Platform!" → "acme-platform".
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let trimmed: String = out.trim_matches('-').chars().take(64).collect();
    let trimmed = trimmed.trim_end_matches('-').to_string();
    if trimmed.is_empty() {
        "team".to_string()
    } else {
        trimmed
    }
}

pub fn validate_project_ref(s: &str) -> Result<String, ValidationError> {
    let v = s.trim().to_lowercase();
    if PROJECT_REF.is_match(&v) {
        Ok(v)
    } else {
        Err(ValidationError::new(
            "project_id",
            "expected a project slug, team/project, or project id",
        ))
    }
}

pub fn validate_email(s: Option<&str>) -> Result<Option<String>, ValidationError> {
    match s.map(str::trim) {
        None | Some("") => Ok(None),
        Some(e) if e.len() <= 200 && EMAIL.is_match(e) => Ok(Some(e.to_lowercase())),
        Some(_) => Err(ValidationError::new("email", "invalid email address")),
    }
}

pub fn validate_client_type(s: &str) -> Result<String, ValidationError> {
    let v = s.trim().to_lowercase();
    if limits::CLIENT_TYPES.contains(&v.as_str()) {
        Ok(v)
    } else {
        Err(ValidationError::new(
            "client_type",
            format!("one of {}", limits::CLIENT_TYPES.join(", ")),
        ))
    }
}

pub fn display_name(s: &str) -> Result<String, ValidationError> {
    required("display_name", s, limits::DISPLAY_NAME)
}

pub fn team_name(s: &str) -> Result<String, ValidationError> {
    required("team_name", s, limits::TEAM_NAME)
}

pub fn agent_name(s: &str) -> Result<String, ValidationError> {
    required("agent_name", s, limits::AGENT_NAME)
}

fn normalize_tag(tag: &str) -> String {
    let lowered = tag.trim().to_lowercase();
    let mut out = String::new();
    let mut dash = false;
    for c in lowered.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/') {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').chars().take(limits::TAG).collect()
}

fn validate_details(d: &ContextDetails) -> Result<ContextDetails, ValidationError> {
    if d.decisions.len() > limits::DETAIL_LIST {
        return Err(ValidationError::new(
            "details.decisions",
            format!("at most {} items", limits::DETAIL_LIST),
        ));
    }
    let mut decisions = Vec::new();
    for (i, dec) in d.decisions.iter().enumerate() {
        let decision = clean_text(&dec.decision);
        if decision.is_empty() {
            continue;
        }
        if decision.chars().count() > limits::DECISION {
            return Err(ValidationError::new(
                format!("details.decisions[{i}].decision"),
                "too long",
            ));
        }
        let rationale = optional(
            &format!("details.decisions[{i}].rationale"),
            dec.rationale.as_deref(),
            limits::DETAIL_ITEM,
        )?;
        decisions.push(Decision {
            decision,
            rationale,
        });
    }
    Ok(ContextDetails {
        implementation: optional(
            "details.implementation",
            d.implementation.as_deref(),
            limits::IMPLEMENTATION,
        )?,
        decisions,
        bugs_fixed: list(
            "details.bugs_fixed",
            &d.bugs_fixed,
            limits::DETAIL_LIST,
            limits::DETAIL_ITEM,
        )?,
        api_changes: list(
            "details.api_changes",
            &d.api_changes,
            limits::DETAIL_LIST,
            limits::DETAIL_ITEM,
        )?,
        limitations: list(
            "details.limitations",
            &d.limitations,
            limits::DETAIL_LIST,
            limits::DETAIL_ITEM,
        )?,
        pending_work: list(
            "details.pending_work",
            &d.pending_work,
            limits::DETAIL_LIST,
            limits::DETAIL_ITEM,
        )?,
        findings: list(
            "details.findings",
            &d.findings,
            limits::DETAIL_LIST,
            limits::DETAIL_ITEM,
        )?,
    })
}

/// Normalises and validates a context draft. The returned draft is safe to store.
pub fn validate_draft(draft: &ContextDraft) -> Result<ContextDraft, ValidationError> {
    let files = list("files", &draft.files, limits::FILES, limits::FILE_PATH)?;
    if draft.commits.len() > limits::COMMITS {
        return Err(ValidationError::new(
            "commits",
            format!("at most {} items", limits::COMMITS),
        ));
    }
    let mut commits = Vec::new();
    for (i, c) in draft.commits.iter().enumerate() {
        let v = c.trim().to_lowercase();
        if v.is_empty() {
            continue;
        }
        if !COMMIT.is_match(&v) {
            return Err(ValidationError::new(
                format!("commits[{i}]"),
                "expected a git commit SHA (7-64 hex chars)",
            ));
        }
        if !commits.contains(&v) {
            commits.push(v);
        }
    }
    if draft.tags.len() > limits::TAGS {
        return Err(ValidationError::new(
            "tags",
            format!("at most {} items", limits::TAGS),
        ));
    }
    let mut tags = Vec::new();
    for t in &draft.tags {
        let v = normalize_tag(t);
        if !v.is_empty() && !tags.contains(&v) {
            tags.push(v);
        }
    }
    let details = match &draft.details {
        Some(d) => {
            let v = validate_details(d)?;
            if v.is_empty() { None } else { Some(v) }
        }
        None => None,
    };
    Ok(ContextDraft {
        title: required("title", &draft.title, limits::TITLE)?,
        summary: required("summary", &draft.summary, limits::SUMMARY)?,
        category: draft.category,
        files,
        branch: optional("branch", draft.branch.as_deref(), limits::BRANCH)?,
        commits,
        tags,
        details,
        repository: optional(
            "repository",
            draft.repository.as_deref(),
            limits::REPOSITORY,
        )?,
    })
}

/// Validated `ask_teammate` query. A teammate of `*` or empty means "anyone".
#[derive(Debug, Clone, PartialEq)]
pub struct ValidQuery {
    pub teammate: Option<String>,
    pub question: String,
    pub category: Option<crate::types::Category>,
    pub limit: u32,
}

pub fn validate_query(q: &AskQuery) -> Result<ValidQuery, ValidationError> {
    let teammate = q.teammate.as_deref().map(clean_text).filter(|t| {
        !t.is_empty()
            && t != "*"
            && !t.eq_ignore_ascii_case("any")
            && !t.eq_ignore_ascii_case("anyone")
    });
    if let Some(t) = &teammate
        && t.chars().count() > limits::DISPLAY_NAME
    {
        return Err(ValidationError::new("teammate", "too long"));
    }
    Ok(ValidQuery {
        teammate: teammate.map(|t| t.trim_start_matches('@').to_string()),
        question: required("question", &q.question, limits::QUESTION)?,
        category: q.category,
        limit: q
            .limit
            .unwrap_or(limits::DEFAULT_SEARCH_RESULTS)
            .clamp(1, limits::SEARCH_RESULTS),
    })
}

/// A live request after validation.
#[derive(Debug, Clone)]
pub struct ValidRequest {
    pub teammate: String,
    pub question: String,
    pub context: Option<String>,
    pub wait_seconds: u32,
}

pub fn validate_request(r: &RequestTeammateInput) -> Result<ValidRequest, ValidationError> {
    let teammate = clean_text(&r.teammate)
        .trim_start_matches('@')
        .to_lowercase();
    if teammate.is_empty() {
        return Err(ValidationError::new("teammate", "must not be empty"));
    }
    if teammate.chars().count() > limits::DISPLAY_NAME {
        return Err(ValidationError::new("teammate", "too long"));
    }
    Ok(ValidRequest {
        teammate,
        question: required("question", &r.question, limits::REQUEST_QUESTION)?,
        context: optional("context", r.context.as_deref(), limits::REQUEST_CONTEXT)?,
        wait_seconds: clamp_wait(r.wait_seconds, limits::REQUEST_DEFAULT_WAIT_SECS),
    })
}

/// Bounds a requested wait to what a tool call may hold open.
pub fn clamp_wait(requested: Option<u32>, default: u32) -> u32 {
    requested
        .unwrap_or(default)
        .min(limits::REQUEST_MAX_WAIT_SECS)
}

/// An answer after validation: `(answer, approval_reason)`.
pub fn validate_answer(
    a: &AnswerRequestInput,
) -> Result<(String, Option<String>), ValidationError> {
    if a.needs_approval && a.decline {
        return Err(ValidationError::new(
            "decline",
            "cannot both decline and ask for approval",
        ));
    }
    Ok((
        required("answer", &a.answer, limits::REQUEST_ANSWER)?,
        optional(
            "approval_reason",
            a.approval_reason.as_deref(),
            limits::APPROVAL_REASON,
        )?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Category;

    fn draft() -> ContextDraft {
        ContextDraft {
            title: "  JWT auth\u{0007} ".into(),
            summary: "Added middleware".into(),
            category: Category::Feature,
            files: vec!["src/a.rs".into(), "src/a.rs".into(), " ".into()],
            branch: Some("".into()),
            commits: vec!["ABC1234".into()],
            tags: vec!["Auth Flow".into(), "auth flow".into(), "JWT".into()],
            details: Some(ContextDetails::default()),
            repository: None,
        }
    }

    #[test]
    fn normalizes_a_draft() {
        let d = validate_draft(&draft()).unwrap();
        assert_eq!(d.title, "JWT auth");
        assert_eq!(d.files, vec!["src/a.rs"]);
        assert_eq!(d.branch, None);
        assert_eq!(d.commits, vec!["abc1234"]);
        assert_eq!(d.tags, vec!["auth-flow", "jwt"]);
        assert_eq!(d.details, None);
    }

    #[test]
    fn rejects_bad_input() {
        let mut d = draft();
        d.commits = vec!["not-a-sha".into()];
        assert_eq!(validate_draft(&d).unwrap_err().field, "commits[0]");
        let mut d = draft();
        d.title = "x".repeat(limits::TITLE + 1);
        assert_eq!(validate_draft(&d).unwrap_err().field, "title");
        let mut d = draft();
        d.summary = "   ".into();
        assert_eq!(validate_draft(&d).unwrap_err().field, "summary");
    }

    #[test]
    fn validates_slugs_and_project_refs() {
        assert!(is_slug("acme-api"));
        assert!(!is_slug("-acme"));
        assert!(!is_slug("Acme"));
        assert_eq!(validate_project_ref("Acme/API").unwrap(), "acme/api");
        assert!(validate_project_ref("a/b/c").is_err());
        assert!(validate_project_ref("3f2b8c1e-8d4a-4b6e-9f1a-2c3d4e5f6a7b").is_ok());
        assert_eq!(slugify("Acme Platform!"), "acme-platform");
        assert_eq!(slugify("***"), "team");
    }

    #[test]
    fn query_teammate_wildcards() {
        let q = validate_query(&AskQuery {
            teammate: Some("*".into()),
            question: "how?".into(),
            category: None,
            limit: Some(50),
        })
        .unwrap();
        assert_eq!(q.teammate, None);
        assert_eq!(q.limit, limits::SEARCH_RESULTS);
        let q = validate_query(&AskQuery {
            teammate: Some("@bob".into()),
            question: "how?".into(),
            category: None,
            limit: None,
        })
        .unwrap();
        assert_eq!(q.teammate.as_deref(), Some("bob"));
        assert_eq!(q.limit, limits::DEFAULT_SEARCH_RESULTS);
    }
}
