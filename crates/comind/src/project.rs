//! Git helpers and "which CoMind project does this directory belong to".

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::config::{AutoShare, LocalConfig, find_repo_config};

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

pub fn git_root(dir: &Path) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

pub fn git_branch(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD")
}

pub fn git_head(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "HEAD"])
}

pub fn git_remote(dir: &Path) -> Option<String> {
    git(dir, &["remote", "get-url", "origin"])
        .and_then(|r| comind_core::text::normalize_repo_url(&r))
}

/// Commits reachable from HEAD but not from `base` (newest first, capped).
pub fn commits_since(dir: &Path, base: &str, max: usize) -> Vec<String> {
    if !base.chars().all(|c| c.is_ascii_hexdigit()) {
        return Vec::new();
    }
    git(
        dir,
        &[
            "rev-list",
            "--max-count",
            &max.to_string(),
            &format!("{base}..HEAD"),
        ],
    )
    .map(|s| s.lines().map(str::to_string).collect())
    .unwrap_or_default()
}

/// Canonical key used for local project links: the git root, else the directory itself.
pub fn link_key(dir: &Path) -> String {
    let base = git_root(dir).unwrap_or_else(|| dir.to_path_buf());
    std::fs::canonicalize(&base)
        .unwrap_or(base)
        .to_string_lossy()
        .to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub reference: String,
    pub source: &'static str,
    pub repo_root: Option<PathBuf>,
    /// Per-repository override from `.comind.json`.
    pub auto_share: Option<AutoShare>,
}

/// Resolution order: `COMIND_PROJECT`, `.comind.json` (repo, shared), local link (this machine).
/// Never guesses: unlinked directories are never auto-shared.
pub fn resolve(dir: &Path, cfg: &LocalConfig) -> Option<Resolved> {
    let root = git_root(dir);
    if let Ok(p) = std::env::var("COMIND_PROJECT")
        && !p.trim().is_empty()
    {
        return Some(Resolved {
            reference: p.trim().to_lowercase(),
            source: "COMIND_PROJECT",
            repo_root: root,
            auto_share: None,
        });
    }
    if let Some((_, rc)) = find_repo_config(dir, root.as_deref()) {
        return Some(Resolved {
            reference: rc.project.to_lowercase(),
            source: ".comind.json",
            repo_root: root,
            auto_share: rc.auto_share,
        });
    }
    cfg.project_links.get(&link_key(dir)).map(|p| Resolved {
        reference: p.clone(),
        source: "local link",
        repo_root: root,
        auto_share: None,
    })
}

/// Converts absolute paths inside the repository to repository-relative ones.
pub fn relative_to(path: &str, root: Option<&Path>) -> String {
    let p = Path::new(path);
    if let Some(root) = root {
        // Compare both the literal and canonical forms (e.g. macOS /var → /private/var).
        let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        for (path, base) in [
            (&canon, &canon_root),
            (&p.to_path_buf(), &root.to_path_buf()),
            (&p.to_path_buf(), &canon_root),
        ] {
            if let Ok(rel) = path.strip_prefix(base) {
                return rel.to_string_lossy().to_string();
            }
        }
    }
    path.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(dir.path())
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "git {args:?}"
            );
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["remote", "add", "origin", "git@github.com:acme/api.git"]);
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "init"]);
        dir
    }

    #[test]
    fn reads_git_metadata() {
        let r = repo();
        assert_eq!(git_branch(r.path()).as_deref(), Some("main"));
        assert_eq!(git_head(r.path()).unwrap().len(), 40);
        assert_eq!(
            git_remote(r.path()).as_deref(),
            Some("https://github.com/acme/api")
        );
        let head = git_head(r.path()).unwrap();
        assert!(commits_since(r.path(), &head, 10).is_empty());
    }

    #[test]
    fn resolves_links_and_never_guesses() {
        let r = repo();
        let mut cfg = LocalConfig::default();
        assert_eq!(resolve(r.path(), &cfg), None);
        cfg.project_links
            .insert(link_key(r.path()), "acme/api".into());
        let nested = r.path().join("src");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(resolve(&nested, &cfg).unwrap().reference, "acme/api");
        std::fs::write(
            r.path().join(".comind.json"),
            r#"{"project":"acme/web","autoShare":"off"}"#,
        )
        .unwrap();
        let res = resolve(&nested, &cfg).unwrap();
        assert_eq!(res.reference, "acme/web");
        assert_eq!(res.auto_share, Some(AutoShare::Off));
    }

    #[test]
    fn makes_paths_relative() {
        let r = repo();
        let abs = r.path().join("src/lib.rs");
        assert_eq!(
            relative_to(abs.to_str().unwrap(), Some(r.path())),
            "src/lib.rs"
        );
        assert_eq!(relative_to("src/x.rs", Some(r.path())), "src/x.rs");
    }
}
