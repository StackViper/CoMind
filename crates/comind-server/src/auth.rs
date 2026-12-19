//! Agent tokens, invite codes and the authentication middleware.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use comind_core::limits::{INVITE_PREFIX, TOKEN_PREFIX};
use comind_core::text::sha256_hex;
use uuid::Uuid;

use crate::app::AppState;
use crate::error::AppError;
use crate::ratelimit::QUARTER_HOUR;

/// The authenticated caller: always derived from the bearer token, never from request input.
#[derive(Debug, Clone)]
pub struct Principal {
    pub user_id: Uuid,
    pub agent_id: Uuid,
    pub display_name: String,
    pub agent_name: String,
    pub client_type: String,
}

/// Returns `(token, sha256 hash, display prefix)`. The token carries 256 bits of randomness.
pub fn generate_token() -> (String, String, String) {
    let bytes: [u8; 32] = rand::random();
    let token = format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    let hash = hash_token(&token);
    let prefix: String = token.chars().take(TOKEN_PREFIX.len() + 4).collect();
    (token, hash, prefix)
}

pub fn hash_token(token: &str) -> String {
    sha256_hex(token.trim().as_bytes())
}

// Crockford base32: no I, L, O, U, so codes survive being read aloud or retyped.
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Generates an invite code like `CM-7KQ2-9XHD` (40 bits).
pub fn generate_invite_code() -> String {
    let bytes: [u8; 8] = rand::random();
    let chars: String = bytes
        .iter()
        .map(|b| CROCKFORD[(b & 31) as usize] as char)
        .collect();
    format!("{INVITE_PREFIX}-{}-{}", &chars[..4], &chars[4..])
}

/// Accepts a raw code, a `CM-…` code with any separators, or an invite URL ending in the code.
pub fn normalize_invite_code(input: &str) -> Option<String> {
    let last = input.trim().trim_end_matches('/').rsplit('/').next()?;
    let mut s: String = last
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    if s.len() == 10 && s.starts_with(INVITE_PREFIX) {
        s = s[INVITE_PREFIX.len()..].to_string();
    }
    (s.len() == 8 && s.bytes().all(|b| CROCKFORD.contains(&b))).then_some(s)
}

pub fn hash_invite(normalized: &str) -> String {
    sha256_hex(format!("comind-invite:{normalized}").as_bytes())
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

/// Client IP, honouring `X-Forwarded-For` only when the deployment says a proxy is trusted.
pub fn client_ip(
    headers: &HeaderMap,
    connect: Option<&ConnectInfo<SocketAddr>>,
    trust_proxy: bool,
) -> String {
    if trust_proxy
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return ip.to_string();
    }
    connect
        .map(|c| c.0.ip().to_string())
        .unwrap_or_else(|| "unknown".into())
}

#[derive(sqlx::FromRow)]
struct AgentLookup {
    agent_id: Uuid,
    user_id: Uuid,
    agent_name: String,
    client_type: String,
    display_name: String,
}

/// Resolves a bearer token to a principal (system query: no identity exists yet).
pub async fn authenticate(state: &AppState, token: &str) -> Result<Principal, AppError> {
    if !token.starts_with(TOKEN_PREFIX) || token.len() > 200 {
        return Err(AppError::Unauthorized);
    }
    let row: Option<AgentLookup> = sqlx::query_as(
        "select a.id as agent_id, a.user_id, a.name as agent_name, a.client_type, u.display_name
         from comind.agents a join comind.users u on u.id = a.user_id
         where a.token_hash = $1 and a.revoked_at is null",
    )
    .bind(hash_token(token))
    .fetch_optional(&state.pool)
    .await?;
    let row = row.ok_or(AppError::Unauthorized)?;
    state.seen.touch(state, row.agent_id);
    Ok(Principal {
        user_id: row.user_id,
        agent_id: row.agent_id,
        display_name: row.display_name,
        agent_name: row.agent_name,
        client_type: row.client_type,
    })
}

/// Middleware: requires a valid agent token and stores the `Principal` in request extensions
/// (the MCP service reads it from there via `http::request::Parts`).
pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let ip = client_ip(
        req.headers(),
        req.extensions().get::<ConnectInfo<SocketAddr>>(),
        state.config.trust_proxy,
    );
    let fail_key = format!("authfail:{ip}");
    let limit = state.config.limits.auth_failures_per_15m_per_ip;
    if state.limiter.is_blocked(&fail_key, limit, QUARTER_HOUR) {
        return Err(AppError::RateLimited {
            retry_after_secs: 900,
        });
    }
    let Some(token) = bearer(req.headers()).map(str::to_string) else {
        let _ = state.limiter.check(&fail_key, limit, QUARTER_HOUR);
        return Err(AppError::Unauthorized);
    };
    let principal = match authenticate(&state, &token).await {
        Ok(p) => p,
        Err(e) => {
            if matches!(e, AppError::Unauthorized) {
                let _ = state.limiter.check(&fail_key, limit, QUARTER_HOUR);
            }
            return Err(e);
        }
    };
    state.limiter.check(
        &format!("api:{}", principal.agent_id),
        state.config.limits.api_per_hour,
        crate::ratelimit::HOUR,
    )?;
    req.extensions_mut().insert(principal);
    Ok(next.run(req).await)
}

/// Updates `agents.last_seen_at` at most every five minutes per agent, off the request path.
#[derive(Default)]
pub struct SeenThrottle {
    last: Mutex<HashMap<Uuid, Instant>>,
}

impl SeenThrottle {
    fn touch(&self, state: &AppState, agent_id: Uuid) {
        {
            let mut map = self.last.lock().expect("seen lock");
            if map
                .get(&agent_id)
                .is_some_and(|t| t.elapsed() < Duration::from_secs(300))
            {
                return;
            }
            map.insert(agent_id, Instant::now());
        }
        let pool = state.pool.clone();
        tokio::spawn(async move {
            let _ = sqlx::query("update comind.agents set last_seen_at = now() where id = $1")
                .bind(agent_id)
                .execute(&pool)
                .await;
        });
    }
}

/// Constant-time comparison for shared secrets such as the team-creation token.
pub fn secure_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Extractor for the caller's IP (see `client_ip`).
pub struct ClientIp(pub String);

impl axum::extract::FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(client_ip(
            &parts.headers,
            parts.extensions.get::<ConnectInfo<SocketAddr>>(),
            state.config.trust_proxy,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_prefixed_random_and_hashed() {
        let (t1, h1, p1) = generate_token();
        let (t2, _, _) = generate_token();
        assert!(t1.starts_with(TOKEN_PREFIX));
        assert_ne!(t1, t2);
        assert_eq!(h1, hash_token(&t1));
        assert!(t1.starts_with(&p1));
        assert_eq!(h1.len(), 64);
    }

    #[test]
    fn invite_codes_round_trip_through_normalization() {
        let code = generate_invite_code();
        let n = normalize_invite_code(&code).unwrap();
        assert_eq!(n.len(), 8);
        assert_eq!(normalize_invite_code(&code.to_lowercase()).unwrap(), n);
        assert_eq!(
            normalize_invite_code(&format!("https://x.example/join/{code}")).unwrap(),
            n
        );
        assert_eq!(normalize_invite_code(&n).unwrap(), n);
        assert!(normalize_invite_code("nope").is_none());
    }

    #[test]
    fn confusable_characters_are_mapped() {
        assert_eq!(normalize_invite_code("CM-OOIL-ABCD").unwrap(), "0011ABCD");
    }

    #[test]
    fn secure_eq_works() {
        assert!(secure_eq("abc", "abc"));
        assert!(!secure_eq("abc", "abd"));
        assert!(!secure_eq("abc", "abcd"));
    }
}
