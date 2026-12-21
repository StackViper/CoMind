//! Local configuration (`~/.config/comind/config.json`) and the optional
//! repository file `.comind.json`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AutoShare {
    Auto,
    /// The default: Claude drafts the summary and shares only after the user agrees.
    #[default]
    Review,
    Off,
}

impl AutoShare {
    pub fn parse(s: &str) -> Option<AutoShare> {
        match s.to_lowercase().as_str() {
            "auto" | "on" | "true" => Some(AutoShare::Auto),
            "review" => Some(AutoShare::Review),
            "off" | "false" => Some(AutoShare::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AutoShare::Auto => "auto",
            AutoShare::Review => "review",
            AutoShare::Off => "off",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    pub version: u32,
    pub server_url: Option<String>,
    pub user_id: Option<String>,
    pub agent_id: Option<String>,
    pub display_name: Option<String>,
    /// Automatic sharing at the end of meaningful work: auto, review (ask the user first) or off.
    pub auto_share: AutoShare,
    /// Send prompt keywords (never the prompt) to look for relevant teammate context.
    pub prompt_hints: bool,
    pub min_files_for_share: usize,
    pub share_cooldown_minutes: i64,
    /// Repository root (absolute path) → project reference.
    pub project_links: BTreeMap<String, String>,
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            version: 1,
            server_url: None,
            user_id: None,
            agent_id: None,
            display_name: None,
            auto_share: AutoShare::Review,
            prompt_hints: true,
            min_files_for_share: 2,
            share_cooldown_minutes: 15,
            project_links: BTreeMap::new(),
        }
    }
}

/// `$COMIND_HOME`, else `~/.config/comind` (`%APPDATA%\comind` on Windows).
pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("COMIND_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(h);
    }
    if cfg!(windows) {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("comind")
    } else {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("comind")
    }
}

fn config_path() -> PathBuf {
    home().join("config.json")
}

/// Writes atomically with owner-only permissions.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent")?;
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    ));
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("writing {}", tmp.display()))?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load() -> LocalConfig {
    match fs::read(config_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => LocalConfig::default(),
    }
}

pub fn save(cfg: &LocalConfig) -> Result<()> {
    write_private(&config_path(), &serde_json::to_vec_pretty(cfg)?)
}

/// HTTPS is required except for loopback development servers (or `COMIND_ALLOW_INSECURE=1`).
pub fn validate_server_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/').to_string();
    let Some((scheme, rest)) = url.split_once("://") else {
        bail!("server URL must start with https://");
    };
    let host = rest
        .split('/')
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    let hostname = if host.starts_with('[') {
        host.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host.split(':').next().unwrap_or("")
    };
    if hostname.is_empty() {
        bail!("server URL has no host");
    }
    let loopback = matches!(hostname, "localhost" | "127.0.0.1" | "::1");
    match scheme.to_lowercase().as_str() {
        "https" => Ok(url),
        "http" if loopback || std::env::var("COMIND_ALLOW_INSECURE").is_ok_and(|v| v == "1") => {
            Ok(url)
        }
        "http" => bail!(
            "refusing plain http:// for a remote server; use https:// (or set COMIND_ALLOW_INSECURE=1 for testing)"
        ),
        other => bail!("unsupported URL scheme '{other}'"),
    }
}

/// `.comind.json`, committed at the repository root so every teammate resolves the same project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoConfig {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "autoShare")]
    pub auto_share: Option<AutoShare>,
}

pub const REPO_FILE: &str = ".comind.json";

/// Finds `.comind.json` in `start` or its ancestors, stopping at `stop` (the git root) when given.
pub fn find_repo_config(start: &Path, stop: Option<&Path>) -> Option<(PathBuf, RepoConfig)> {
    let mut dir = Some(start);
    while let Some(d) = dir {
        let candidate = d.join(REPO_FILE);
        if let Ok(bytes) = fs::read(&candidate)
            && let Ok(cfg) = serde_json::from_slice::<RepoConfig>(&bytes)
        {
            return Some((candidate, cfg));
        }
        if stop.is_some_and(|s| s == d) {
            break;
        }
        dir = d.parent();
    }
    None
}

/// Set `COMIND_SHARE=off` in a terminal and nothing is shared from Claude Code sessions
/// started there: the Stop hook never asks, and the bridge and `comind share` refuse.
/// Reading teammates' context still works.
pub const SHARE_ENV: &str = "COMIND_SHARE";

pub fn share_off(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(
            v.trim().to_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    })
}

/// True when this process (and so this terminal's Claude Code session) has sharing turned off.
pub fn share_off_here() -> bool {
    share_off(std::env::var(SHARE_ENV).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_env_turns_sharing_off() {
        for v in ["off", "OFF", " 0 ", "false", "no"] {
            assert!(share_off(Some(v)), "{v}");
        }
        for v in [None, Some(""), Some("on"), Some("1"), Some("auto")] {
            assert!(!share_off(v), "{v:?}");
        }
    }

    #[test]
    fn server_urls_require_https_for_remote_hosts() {
        assert_eq!(
            validate_server_url("https://comind.example.com/").unwrap(),
            "https://comind.example.com"
        );
        assert!(validate_server_url("http://localhost:8787").is_ok());
        assert!(validate_server_url("http://127.0.0.1:8787").is_ok());
        assert!(validate_server_url("http://comind.example.com").is_err());
        assert!(validate_server_url("comind.example.com").is_err());
        assert!(validate_server_url("ftp://x").is_err());
    }

    #[test]
    fn auto_share_parses_aliases() {
        assert_eq!(AutoShare::parse("on"), Some(AutoShare::Auto));
        assert_eq!(AutoShare::parse("REVIEW"), Some(AutoShare::Review));
        assert_eq!(AutoShare::parse("off"), Some(AutoShare::Off));
        assert_eq!(AutoShare::parse("maybe"), None);
    }

    #[test]
    fn finds_repo_config_in_ancestors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join(REPO_FILE),
            r#"{"project":"acme/api","autoShare":"review"}"#,
        )
        .unwrap();
        let nested = root.join("src/deep");
        fs::create_dir_all(&nested).unwrap();
        let (_, cfg) = find_repo_config(&nested, Some(root)).unwrap();
        assert_eq!(cfg.project, "acme/api");
        assert_eq!(cfg.auto_share, Some(AutoShare::Review));
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/creds.json");
        write_private(&path, b"{}").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
