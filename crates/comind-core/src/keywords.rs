//! Turns a natural-language question into search keywords and safe
//! PostgreSQL tsquery groups. Used on the client (so prompt hints never upload
//! the raw prompt) and on the server (which never trusts client-built queries).

use std::collections::HashSet;
use std::sync::LazyLock;

static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "a about above after again against all am an and any are aren as at be because been before being below between both \
     but by can cannot could couldn did didn do does doesn doing don down during each few for from further had hadn has \
     hasn have haven having he her here hers herself him himself his how i if in into is isn it its itself just me more \
     most mustn my myself no nor not now of off on once only or other ought our ours ourselves out over own same shan she \
     should shouldn so some such than that the their theirs them themselves then there these they this those through to \
     too under until up very was wasn we were weren what when where which while who whom why with won would wouldn you \
     your yours yourself yourselves also via per etc ll ve re"
        .split_whitespace()
        .collect()
});

// Task filler: words that describe the request rather than its subject.
static FILLER: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "please implement implementing implementation add adding create creating make making build building write writing \
     use using used existing current need needs want wants like new code task help fix fixing update updating change \
     changing get got thing things stuff way ways sure able look looking find check ensure handle handling work working \
     will really maybe something anything everything another based follow following done doing start starting continue \
     continuing let lets go going setup set"
        .split_whitespace()
        .collect()
});

// Words that ask what was shared ("what has Shivam shared lately?") rather
// than about a subject. A question made only of these (and teammate names)
// has no topic to search for.
static BROWSE: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "share shares shared sharing worked recent recently latest lately news progress today yesterday week \
     context note notes entry entries learned know knows show tell list summarize summary \
     team teams teammate teammates everyone anyone someone somebody colleague colleagues"
        .split_whitespace()
        .collect()
});

// The subset of BROWSE that is about the team as a whole.
static TEAM: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "team teams teammate teammates everyone anyone someone somebody colleague colleagues"
        .split_whitespace()
        .collect()
});

// Short technical terms worth keeping despite their length.
static SHORT_ALLOWED: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "api db ui ux ci cd jwt sql orm s3 k8s gql rpc sso otp mfa cli sdk css dns tls ssl cdn iam rls mcp llm"
        .split_whitespace()
        .collect()
});

/// Small synonym table so "authentication" finds entries written about "auth", etc.
fn synonyms(term: &str) -> &'static [&'static str] {
    match term {
        "auth" => &["authentication", "authorization"],
        "authentication" => &["auth", "login"],
        "authorization" => &["auth", "permission", "rbac"],
        "login" => &["auth", "signin"],
        "jwt" => &["auth", "token"],
        "oauth" => &["auth", "sso"],
        "protect" | "protected" | "protection" => &["auth", "middleware", "guard"],
        "permission" | "permissions" => &["authorization", "rbac", "role"],
        "database" => &["db", "postgres", "schema"],
        "db" => &["database", "postgres"],
        "postgres" | "postgresql" => &["database", "db", "sql"],
        "endpoint" | "endpoints" => &["route", "api", "handler"],
        "route" | "routes" => &["endpoint", "router"],
        "api" => &["endpoint", "route"],
        "test" | "tests" => &["spec", "testing"],
        "config" => &["configuration", "settings", "env"],
        "env" => &["environment", "config"],
        "frontend" => &["ui", "client", "react"],
        "backend" => &["server", "api"],
        "deploy" => &["deployment", "railway", "release"],
        "deployment" => &["deploy", "release"],
        "error" | "errors" => &["exception", "bug"],
        "bug" => &["fix", "error", "issue"],
        "cache" => &["caching", "redis"],
        "payment" | "payments" => &["billing", "stripe", "checkout"],
        "billing" => &["payment", "stripe", "subscription"],
        "email" => &["mail", "smtp", "notification"],
        "upload" | "uploads" => &["file", "storage", "s3"],
        "queue" => &["job", "worker"],
        "migration" | "migrations" => &["schema", "database"],
        _ => &[],
    }
}

/// Splits camelCase / snake_case / kebab-case text into lower-case tokens.
fn tokenize(text: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(text.len() + 8);
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev
            && (p.is_ascii_lowercase() || p.is_ascii_digit())
            && c.is_ascii_uppercase()
        {
            spaced.push(' ');
        }
        spaced.push(c);
        prev = Some(c);
    }
    spaced
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// Extracts up to `max` distinct, meaningful keywords in order of appearance.
pub fn extract_keywords(text: &str, max: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for token in tokenize(text) {
        if seen.contains(&token)
            || STOPWORDS.contains(token.as_str())
            || FILLER.contains(token.as_str())
            || token.chars().all(|c| c.is_ascii_digit())
            || (token.len() < 3 && !SHORT_ALLOWED.contains(token.as_str()))
            || token.len() > 40
        {
            continue;
        }
        seen.insert(token.clone());
        out.push(token);
        if out.len() >= max {
            break;
        }
    }
    out
}

/// True for keywords that ask what was shared rather than naming a subject.
pub fn is_browse_word(term: &str) -> bool {
    BROWSE.contains(term)
}

/// True for keywords that refer to the team as a whole ("teammates", "everyone").
pub fn is_team_word(term: &str) -> bool {
    TEAM.contains(term)
}

/// Only `[a-z0-9]` survives, so terms can never inject tsquery operators.
pub fn sanitize_term(term: &str) -> String {
    term.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(40)
        .collect()
}

/// Builds one tsquery group per keyword, e.g. `(authentication:* | auth:* | login:*)`.
/// Groups are OR-ed by the caller; the number of matching groups measures coverage.
pub fn build_query_groups(keywords: &[String]) -> Vec<String> {
    let mut groups = Vec::new();
    for raw in keywords {
        let kw = sanitize_term(raw);
        if kw.is_empty() {
            continue;
        }
        let mut variants = vec![kw.clone()];
        for s in synonyms(&kw) {
            let s = sanitize_term(s);
            if !s.is_empty() && !variants.contains(&s) {
                variants.push(s);
            }
        }
        if variants.len() == 1 {
            groups.push(format!("{kw}:*"));
        } else {
            groups.push(format!(
                "({})",
                variants
                    .iter()
                    .map(|v| format!("{v}:*"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ));
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_subject_words_and_drops_filler() {
        let kws = extract_keywords(
            "Implement the protected API endpoints using our existing authentication architecture.",
            12,
        );
        assert_eq!(
            kws,
            vec![
                "protected",
                "api",
                "endpoints",
                "authentication",
                "architecture"
            ]
        );
    }

    #[test]
    fn splits_identifiers() {
        let kws = extract_keywords("Where is requireAuth used in user_service?", 12);
        assert_eq!(kws, vec!["require", "auth", "user", "service"]);
    }

    #[test]
    fn respects_max() {
        assert_eq!(
            extract_keywords("alpha bravo charlie delta echo", 2),
            vec!["alpha", "bravo"]
        );
    }

    #[test]
    fn sanitizes_tsquery_operators() {
        assert_eq!(sanitize_term("auth:*|!&(drop)"), "authdrop");
        let groups = build_query_groups(&["x');drop table".to_string()]);
        assert_eq!(groups, vec!["xdroptable:*"]);
    }

    #[test]
    fn browse_questions_have_no_subject_words() {
        let topic = |q: &str| -> Vec<String> {
            extract_keywords(q, 12)
                .into_iter()
                .filter(|k| !is_browse_word(k))
                .collect()
        };
        assert!(topic("What has my team shared lately?").is_empty());
        assert!(topic("show me the latest notes from everyone").is_empty());
        assert_eq!(topic("what has shivam been working on"), vec!["shivam"]);
        assert_eq!(topic("react context provider"), vec!["react", "provider"]);
        assert!(is_team_word("teammates") && !is_team_word("shared"));
    }

    #[test]
    fn expands_synonyms_into_groups() {
        let groups = build_query_groups(&["authentication".into(), "architecture".into()]);
        assert_eq!(
            groups,
            vec!["(authentication:* | auth:* | login:*)", "architecture:*"]
        );
    }
}
