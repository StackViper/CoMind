//! Secret detection and redaction.
//!
//! Runs twice: on the developer's machine before anything leaves it (bridge),
//! and again on the server before storage. Rules favour catching real
//! credentials over avoiding the odd false positive, but are tuned not to fire
//! on commit SHAs, UUIDs, file paths, ordinary identifiers or prose.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedactionReport {
    pub count: u32,
    pub types: BTreeSet<String>,
}

impl RedactionReport {
    fn merge(&mut self, other: RedactionReport) {
        self.count += other.count;
        self.types.extend(other.types);
    }

    pub fn types_vec(&self) -> Vec<String> {
        self.types.iter().cloned().collect()
    }
}

fn tag(kind: &str) -> String {
    format!("[REDACTED:{kind}]")
}

type Replacer = fn(&Captures) -> Option<String>;

struct Rule {
    kind: &'static str,
    pattern: Regex,
    /// Returns the replacement, or `None` to keep the match. Defaults to `[REDACTED:<kind>]`.
    replace: Option<Replacer>,
}

fn rule(kind: &'static str, pattern: &str) -> Rule {
    Rule {
        kind,
        pattern: Regex::new(pattern).expect("valid secret pattern"),
        replace: None,
    }
}

fn rule_with(kind: &'static str, pattern: &str, replace: Replacer) -> Rule {
    Rule {
        kind,
        pattern: Regex::new(pattern).expect("valid secret pattern"),
        replace: Some(replace),
    }
}

// Values that are clearly placeholders, references or already-redacted text.
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:\[REDACTED|<[^>]*>|\$\{?[A-Z0-9_]+\}?|process\.env|os\.environ|env\(|getenv|your[-_]|example|changeme|placeholder|dummy|xxx+|\*{3,}|\.\.\.|null|none|undefined|true|false|string|number|secret|password|token|redacted)",
    )
    .unwrap()
});
static DOTTED_REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z_][a-zA-Z0-9_]*(?:\.[a-zA-Z_][a-zA-Z0-9_]*)+$").unwrap());
static CALL_REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_.]*\(").unwrap());
static ENV_STYLE_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9_]+$").unwrap());
static SECRET_LOOKING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9!@#$%^&*+/=_-]").unwrap());

const SECRET_KEY_NAME: &str = r"[A-Za-z0-9_.-]*(?:secret|token|passw(?:or)?d|passwd|pwd|api[_-]?key|apikey|private[_-]?key|access[_-]?key|client[_-]?secret|auth[_-]?key|credentials?|session[_-]?key|signing[_-]?key|encryption[_-]?key)[A-Za-z0-9_.-]*";

fn replace_bearer(c: &Captures) -> Option<String> {
    Some(format!("{} {}", &c[1], tag("bearer-token")))
}

fn replace_url_credentials(c: &Captures) -> Option<String> {
    if PLACEHOLDER.is_match(&c[3]) {
        return None;
    }
    Some(format!("{}{}:{}@", &c[1], &c[2], tag("password")))
}

fn replace_assignment(c: &Captures) -> Option<String> {
    let key_quote = c.get(1).map_or("", |m| m.as_str());
    let key = &c[2];
    let key_quote_close = c.get(3).map_or("", |m| m.as_str());
    let sep = &c[4];
    let quote = c.get(5).map_or("", |m| m.as_str());
    let value = &c[6];
    let quote_close = c.get(7).map_or("", |m| m.as_str());

    if PLACEHOLDER.is_match(value)
        || CALL_REFERENCE.is_match(value)
        || DOTTED_REFERENCE.is_match(value)
    {
        return None;
    }
    // Code/env-style assignments are redacted outright. Prose such as
    // "access tokens: expire after 15m" only counts when the value looks secret.
    let code_like = !key_quote.is_empty()
        || !quote.is_empty()
        || sep.contains('=')
        || ENV_STYLE_KEY.is_match(key);
    if !code_like && !(value.chars().count() >= 8 && SECRET_LOOKING.is_match(value)) {
        return None;
    }
    Some(format!(
        "{key_quote}{key}{key_quote_close}{sep}{quote}{}{quote_close}",
        tag("credential")
    ))
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        rule(
            "private-key",
            r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
        ),
        rule("comind-token", r"\bcomind_pat_[A-Za-z0-9_-]{16,}"),
        rule("anthropic-key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
        rule(
            "openai-key",
            r"\bsk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9_-]{20,}",
        ),
        rule(
            "stripe-key",
            r"\b(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{16,}",
        ),
        rule(
            "github-token",
            r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})",
        ),
        rule("gitlab-token", r"\bglpat-[A-Za-z0-9_-]{20,}"),
        rule("slack-token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}"),
        rule(
            "slack-webhook",
            r"https://hooks\.slack\.com/services/[A-Za-z0-9/_-]+",
        ),
        rule(
            "aws-access-key",
            r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA|ANVA|AIPA)[0-9A-Z]{16}\b",
        ),
        rule("google-api-key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
        rule("npm-token", r"\bnpm_[A-Za-z0-9]{36}\b"),
        rule(
            "sendgrid-key",
            r"\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}",
        ),
        rule("twilio-key", r"\bSK[0-9a-fA-F]{32}\b"),
        rule(
            "supabase-key",
            r"\bsb_(?:secret|publishable)_[A-Za-z0-9_-]{20,}",
        ),
        rule(
            "jwt",
            r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
        ),
        rule_with(
            "bearer-token",
            r"\b(Bearer|Basic|Token)\s+([A-Za-z0-9._~+/=-]{20,})",
            replace_bearer,
        ),
        // scheme://user:password@host — keep the user and host, drop the password.
        rule_with(
            "url-credentials",
            r#"(?i)\b([a-z][a-z0-9+.-]*://)([^\s:/@'"]+):([^\s@/'"]+)@"#,
            replace_url_credentials,
        ),
        // KEY_SECRET=value, "apiKey": "value", password: value …
        rule_with(
            "credential-assignment",
            &format!(
                r#"(?i)(["']?)\b({SECRET_KEY_NAME})(["']?)(\s*(?::=|=>|[:=])\s*)(["'`]?)([^\s"'`,;)}}\]]{{4,}})(["'`]?)"#
            ),
            replace_assignment,
        ),
    ]
});

static HIGH_ENTROPY_CANDIDATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_-]{32,}").unwrap());
static HEX_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]+$").unwrap());

/// Shannon entropy in bits per character.
pub fn shannon_entropy(s: &str) -> f64 {
    let len = s.chars().count();
    if len == 0 {
        return 0.0;
    }
    let mut counts = std::collections::HashMap::new();
    for ch in s.chars() {
        *counts.entry(ch).or_insert(0usize) += 1;
    }
    counts
        .values()
        .map(|&c| {
            let p = c as f64 / len as f64;
            -p * p.log2()
        })
        .sum()
}

fn looks_like_random_secret(s: &str) -> bool {
    if HEX_ONLY.is_match(s) {
        return false; // hashes, commit SHAs
    }
    let has_lower = s.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = s.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = s.chars().any(|c| c.is_ascii_digit());
    has_lower && has_upper && has_digit && shannon_entropy(s) >= 4.5
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '.' | '-')
}

fn apply_rule(text: &str, rule: &Rule, report: &mut RedactionReport) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for caps in rule.pattern.captures_iter(text) {
        let m = caps.get(0).expect("group 0");
        let replacement = match rule.replace {
            Some(f) => f(&caps),
            None => Some(tag(rule.kind)),
        };
        if let Some(r) = replacement {
            out.push_str(&text[last..m.start()]);
            out.push_str(&r);
            last = m.end();
            report.count += 1;
            report.types.insert(rule.kind.to_string());
        }
    }
    out.push_str(&text[last..]);
    out
}

fn apply_entropy(text: &str, report: &mut RedactionReport) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in HIGH_ENTROPY_CANDIDATE.find_iter(text) {
        let before = text[..m.start()].chars().next_back();
        let after = text[m.end()..].chars().next();
        if before.is_some_and(is_token_char) || after.is_some_and(is_token_char) {
            continue; // part of a path or a longer token
        }
        if !looks_like_random_secret(m.as_str()) {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(&tag("high-entropy-string"));
        last = m.end();
        report.count += 1;
        report.types.insert("high-entropy-string".into());
    }
    out.push_str(&text[last..]);
    out
}

/// Redacts secrets from a single string.
pub fn redact_text(input: &str) -> (String, RedactionReport) {
    let mut report = RedactionReport::default();
    let mut text = input.to_string();
    for rule in RULES.iter() {
        text = apply_rule(&text, rule, &mut report);
    }
    text = apply_entropy(&text, &mut report);
    (text, report)
}

/// Redacts every string inside a JSON value in place. Object keys are untouched.
pub fn redact_value(value: &mut Value) -> RedactionReport {
    let mut report = RedactionReport::default();
    match value {
        Value::String(s) => {
            let (text, r) = redact_text(s);
            *s = text;
            report.merge(r);
        }
        Value::Array(items) => items.iter_mut().for_each(|v| report.merge(redact_value(v))),
        Value::Object(map) => map.values_mut().for_each(|v| report.merge(redact_value(v))),
        _ => {}
    }
    report
}

/// Redacts every string field of a serialisable value by round-tripping through JSON.
pub fn redact_serde<T>(value: &T) -> Result<(T, RedactionReport), serde_json::Error>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let mut json = serde_json::to_value(value)?;
    let report = redact_value(&mut json);
    Ok((serde_json::from_value(json)?, report))
}

/// True when the text contains anything the redactor would remove.
pub fn contains_secret(input: &str) -> bool {
    redact_text(input).1.count > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    // Assembled at runtime so this file never contains a literal that real secret scanners would flag.
    fn fake(parts: &[&str]) -> String {
        parts.concat()
    }

    #[test]
    fn redacts_known_credential_formats() {
        let cases = vec![
            (
                fake(&["key ", "AKIA", "IOSFODNN7EXAMPLE", " here"]),
                "aws-access-key",
            ),
            (
                fake(&["token ", "ghp_", &"a".repeat(20), "B1c2D3e4F5g6H7i8J9k0"]),
                "github-token",
            ),
            (
                fake(&["use ", "xoxb-", "1234567890-abcdefghij"]),
                "slack-token",
            ),
            (
                fake(&["stripe ", "sk_", "live_", "4eC39HqLyjWDarjtT1zdp7dc"]),
                "stripe-key",
            ),
            (
                fake(&["ANTHROPIC ", "sk-ant-", "api03-", &"x".repeat(30)]),
                "anthropic-key",
            ),
            (
                fake(&["openai ", "sk-proj-", "Ab1Cd2Ef3Gh4Ij5Kl6Mn7Op8"]),
                "openai-key",
            ),
            (
                fake(&["maps ", "AIza", "SyD-9tSrke72PouQMnMX-a7eZSW0jkFMBWY"]),
                "google-api-key",
            ),
            (fake(&["comind_pat_", &"Zx9".repeat(10)]), "comind-token"),
            (
                fake(&[
                    "Authorization uses ",
                    "eyJhbGciOiJIUzI1NiJ9",
                    ".",
                    "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
                    ".",
                    "dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                ]),
                "jwt",
            ),
            (
                fake(&[
                    "-----BEGIN RSA ",
                    "PRIVATE KEY-----\nMIIEow\n",
                    "-----END RSA ",
                    "PRIVATE KEY-----",
                ]),
                "private-key",
            ),
        ];
        for (input, kind) in cases {
            let (text, report) = redact_text(&input);
            assert!(report.count > 0, "not redacted: {input}");
            assert!(report.types.contains(kind), "{input} → {:?}", report.types);
            assert!(text.contains("[REDACTED:"), "{text}");
        }
    }

    #[test]
    fn keeps_user_and_host_of_credentialed_urls() {
        let (text, _) = redact_text(&fake(&[
            "DATABASE_URL is ",
            "postgres://app:",
            "S3cr3tPass",
            "@db.example.com:5432/app",
        ]));
        assert!(
            text.contains("postgres://app:[REDACTED:password]@db.example.com"),
            "{text}"
        );
        assert!(!text.contains("S3cr3tPass"));
    }

    #[test]
    fn redacts_assignments_but_keeps_key_names() {
        assert_eq!(
            redact_text(&fake(&["JWT_SECRET=", "super", "secretvalue"])).0,
            "JWT_SECRET=[REDACTED:credential]"
        );
        assert_eq!(
            redact_text(&fake(&["DB_PASSWORD=", "post", "gres"])).0,
            "DB_PASSWORD=[REDACTED:credential]"
        );
        assert_eq!(
            redact_text(&fake(&["{\"apiKey\": \"", "abc", "123xyz789", "\"}"])).0,
            "{\"apiKey\": \"[REDACTED:credential]\"}"
        );
        assert_eq!(
            redact_text(&fake(&["password: ", "hunter", "2hunter2"])).0,
            "password: [REDACTED:credential]"
        );
    }

    #[test]
    fn redacts_bearer_tokens() {
        let (text, _) = redact_text(&fake(&[
            "curl -H \"Authorization: Bearer ",
            "abcDEF123",
            "ghiJKL456mnoPQR789",
            "\"",
        ]));
        assert!(text.contains("Bearer [REDACTED:bearer-token]"), "{text}");
    }

    #[test]
    fn redacts_high_entropy_strings() {
        let (_, report) = redact_text(&fake(&[
            "value ",
            "q8Zr2LkP9vXw4Tn7",
            "Bm3Yc6Hd1Fs5Gj0Ka",
            " end",
        ]));
        assert!(report.types.contains("high-entropy-string"));
    }

    #[test]
    fn leaves_ordinary_engineering_text_alone() {
        let safe = [
            "Access tokens: expire after 15 minutes and refresh tokens rotate on use.",
            "The JWT secret is read from process.env.JWT_SECRET in src/config/env.ts.",
            "Set JWT_SECRET=<your-secret> in .env (see .env.example).",
            "commit 9fceb02d0ae598e95dc970b74767f19372d61af8 fixed it",
            "sha256 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "id 3f2b8c1e-8d4a-4b6e-9f1a-2c3d4e5f6a7b",
            "Edited packages/server/src/services/contextService.ts and src/middleware/requireAuth.ts",
            "useAuthenticatedUserSessionRefreshToken handles retries",
            "password_hash: text column, bcrypt cost 12",
            "Bearer tokens are verified by the auth middleware.",
            "Reads JWT_SECRET via std::env::var(\"JWT_SECRET\") at startup.",
        ];
        for input in safe {
            let (text, report) = redact_text(input);
            assert_eq!(report.count, 0, "unexpected redaction: {text}");
            assert_eq!(text, input);
        }
    }

    #[test]
    fn redacts_nested_json() {
        let mut v = serde_json::json!({
            "title": "Configure Stripe",
            "details": { "findings": [fake(&["key ", "sk_", "test_", "4eC39HqLyjWDarjtT1zdp7dc"])] },
        });
        let report = redact_value(&mut v);
        assert_eq!(report.count, 1);
        assert_eq!(v["details"]["findings"][0], "key [REDACTED:stripe-key]");
        assert_eq!(v["title"], "Configure Stripe");
    }

    #[test]
    fn entropy_is_ordered() {
        assert_eq!(shannon_entropy("aaaa"), 0.0);
        assert!(shannon_entropy("q8Zr2LkP9vXw4Tn7Bm3Yc6Hd1Fs5Gj0Ka") > 4.5);
    }
}
