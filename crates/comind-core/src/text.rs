use sha2::{Digest, Sha256};

/// Lower-cased, alphanumeric-only title used to recognise "the same entry, updated".
pub fn title_key(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in title.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_end_matches('-').chars().take(200).collect()
}

pub fn sha256_hex(input: &[u8]) -> String {
    hex::encode(Sha256::digest(input))
}

/// Serialises with sorted object keys (serde_json's default map is ordered), so equal content hashes equally.
pub fn stable_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .map(|v| v.to_string())
        .unwrap_or_default()
}

/// Removes credentials, ports, query strings and `.git` from a git remote; converts scp-style SSH remotes.
pub fn normalize_repo_url(remote: &str) -> Option<String> {
    let remote = remote.trim();
    if remote.is_empty() {
        return None;
    }
    if let Some((scheme, rest)) = remote.split_once("://") {
        if scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = if host_port.starts_with('[') {
            host_port
                .split(']')
                .next()
                .map(|h| format!("{h}]"))
                .unwrap_or_default()
        } else {
            host_port.split(':').next().unwrap_or(host_port).to_string()
        };
        if host.is_empty() {
            return None;
        }
        let path = path.trim_end_matches('/').trim_end_matches(".git");
        return Some(if path.is_empty() {
            format!("https://{host}")
        } else {
            format!("https://{host}/{path}")
        });
    }
    // scp-like: git@github.com:org/repo.git
    let (user_host, path) = remote.split_once(':')?;
    let host = user_host.rsplit('@').next().unwrap_or(user_host);
    if host.is_empty() || host.contains('/') || path.is_empty() {
        return None;
    }
    Some(format!(
        "https://{host}/{}",
        path.trim_start_matches('/')
            .trim_end_matches('/')
            .trim_end_matches(".git")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_keys_ignore_case_and_punctuation() {
        assert_eq!(title_key("JWT Auth: middleware!"), "jwt-auth-middleware");
        assert_eq!(title_key("jwt auth   middleware"), "jwt-auth-middleware");
    }

    #[test]
    fn normalizes_remotes() {
        assert_eq!(
            normalize_repo_url("git@github.com:acme/api.git").as_deref(),
            Some("https://github.com/acme/api")
        );
        assert_eq!(
            normalize_repo_url("https://user:tok3n@github.com/acme/api.git").as_deref(),
            Some("https://github.com/acme/api")
        );
        assert_eq!(
            normalize_repo_url("ssh://git@gitlab.example.com:2222/team/app.git").as_deref(),
            Some("https://gitlab.example.com/team/app")
        );
        assert_eq!(normalize_repo_url("file:///tmp/repo"), None);
        assert_eq!(normalize_repo_url(""), None);
    }

    #[test]
    fn stable_json_sorts_keys() {
        let a = serde_json::json!({"b": 1, "a": 2});
        assert_eq!(stable_json(&a), r#"{"a":2,"b":1}"#);
    }
}
