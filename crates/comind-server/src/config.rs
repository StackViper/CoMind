use std::env;

use anyhow::{Context, Result};

/// Per-window request budgets. Agent budgets are per agent token; IP budgets protect unauthenticated endpoints.
#[derive(Debug, Clone)]
pub struct RateLimits {
    pub share_per_hour: u32,
    pub ask_per_hour: u32,
    pub hints_per_hour: u32,
    pub request_per_hour: u32,
    pub events_per_hour: u32,
    pub api_per_hour: u32,
    pub team_create_per_hour_per_ip: u32,
    pub join_per_hour_per_ip: u32,
    pub auth_failures_per_15m_per_ip: u32,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self {
            share_per_hour: 60,
            ask_per_hour: 300,
            hints_per_hour: 900,
            request_per_hour: 120,
            events_per_hour: 120,
            api_per_hour: 1_800,
            team_create_per_hour_per_ip: 10,
            join_per_hour_per_ip: 30,
            auth_failures_per_15m_per_ip: 50,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub host: String,
    pub port: u16,
    /// Externally visible base URL, used in invite links and for MCP Host validation.
    pub public_url: String,
    /// When set, creating a team requires this value in `x-comind-team-creation-token`.
    pub team_creation_token: Option<String>,
    /// Hostnames accepted on `/mcp` (DNS-rebinding protection). Empty disables the check.
    pub allowed_hosts: Vec<String>,
    /// Trust `X-Forwarded-For` (set when running behind Railway/another proxy).
    pub trust_proxy: bool,
    pub run_migrations: bool,
    pub db_max_connections: u32,
    /// Disable for PgBouncer/Supavisor transaction-mode poolers.
    pub statement_cache: bool,
    pub limits: RateLimits,
}

fn var(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn flag(name: &str, default: bool) -> bool {
    var(name).map_or(default, |v| {
        matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on")
    })
}

fn number<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match var(name) {
        Some(v) => v
            .parse()
            .ok()
            .with_context(|| format!("{name} must be a number")),
        None => Ok(default),
    }
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let port: u16 = number("PORT", 8787)?;
        let public_url = var("PUBLIC_URL")
            .or_else(|| var("RAILWAY_PUBLIC_DOMAIN").map(|d| format!("https://{d}")))
            .unwrap_or_else(|| format!("http://localhost:{port}"))
            .trim_end_matches('/')
            .to_string();

        let allowed_hosts = match var("ALLOWED_HOSTS") {
            Some(v) if v == "*" => Vec::new(),
            Some(v) => v
                .split(',')
                .map(|h| h.trim().to_lowercase())
                .filter(|h| !h.is_empty())
                .collect(),
            None => {
                let mut hosts = vec![
                    "localhost".to_string(),
                    "127.0.0.1".to_string(),
                    "::1".to_string(),
                ];
                if let Some(h) = host_of(&public_url)
                    && !hosts.contains(&h)
                {
                    hosts.push(h);
                }
                hosts
            }
        };

        let d = RateLimits::default();
        Ok(Self {
            database_url: var("DATABASE_URL").context("DATABASE_URL is required")?,
            host: var("HOST").unwrap_or_else(|| "0.0.0.0".into()),
            port,
            public_url,
            team_creation_token: var("TEAM_CREATION_TOKEN"),
            allowed_hosts,
            trust_proxy: flag("TRUST_PROXY", var("RAILWAY_ENVIRONMENT").is_some()),
            run_migrations: flag("RUN_MIGRATIONS", true),
            db_max_connections: number("DB_MAX_CONNECTIONS", 10)?,
            statement_cache: flag("DB_STATEMENT_CACHE", true),
            limits: RateLimits {
                share_per_hour: number("RATE_SHARE_PER_HOUR", d.share_per_hour)?,
                ask_per_hour: number("RATE_ASK_PER_HOUR", d.ask_per_hour)?,
                hints_per_hour: number("RATE_HINTS_PER_HOUR", d.hints_per_hour)?,
                request_per_hour: number("RATE_REQUEST_PER_HOUR", d.request_per_hour)?,
                events_per_hour: number("RATE_EVENTS_PER_HOUR", d.events_per_hour)?,
                api_per_hour: number("RATE_API_PER_HOUR", d.api_per_hour)?,
                team_create_per_hour_per_ip: number(
                    "RATE_TEAM_CREATE_PER_HOUR",
                    d.team_create_per_hour_per_ip,
                )?,
                join_per_hour_per_ip: number("RATE_JOIN_PER_HOUR", d.join_per_hour_per_ip)?,
                auth_failures_per_15m_per_ip: number(
                    "RATE_AUTH_FAILURES_PER_15M",
                    d.auth_failures_per_15m_per_ip,
                )?,
            },
        })
    }

    /// Configuration for tests and embedding: explicit database URL, no migrations side effects.
    pub fn for_database(database_url: impl Into<String>) -> Self {
        Self {
            database_url: database_url.into(),
            host: "127.0.0.1".into(),
            port: 0,
            public_url: "http://localhost".into(),
            team_creation_token: None,
            allowed_hosts: Vec::new(),
            trust_proxy: false,
            run_migrations: true,
            db_max_connections: 5,
            statement_cache: true,
            limits: RateLimits::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::host_of;

    #[test]
    fn extracts_hosts() {
        assert_eq!(
            host_of("https://comind.up.railway.app").as_deref(),
            Some("comind.up.railway.app")
        );
        assert_eq!(
            host_of("http://localhost:8787/x").as_deref(),
            Some("localhost")
        );
    }
}
