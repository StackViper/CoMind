//! CLI command implementations.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use comind_core::untrusted::{format_ask_result, format_share_result, format_teammates};
use comind_core::{
    AddProjectMemberRequest, AskQuery, AskTeammateInput, AskTeammateResult, AuthResponse, Category,
    ContextDraft, ContextListResponse, CreateInviteRequest, CreateProjectRequest,
    CreateTeamRequest, InviteView, JoinTeamRequest, ListTeammatesResult, MeResponse, ProjectRef,
    ProjectsResponse, ShareContextInput, ShareContextResult,
};

use crate::api::{Api, q};
use crate::config::{self, AutoShare, LocalConfig, REPO_FILE, RepoConfig, validate_server_url};
use crate::credentials::{self, Store};
use crate::project;

const TIMEOUT: Duration = Duration::from_secs(15);

pub fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn default_agent_name() -> String {
    let host = std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| {
            std::process::Command::new("hostname")
                .arg("-s")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "local".into());
    format!("claude-code@{host}").chars().take(80).collect()
}

/// Authenticated client for the configured server.
fn session() -> Result<(LocalConfig, Api)> {
    session_with(TIMEOUT)
}

/// A signed-in API client whose calls may take up to `timeout` (for calls that wait on a teammate).
pub(crate) fn session_with(timeout: Duration) -> Result<(LocalConfig, Api)> {
    let cfg = config::load();
    let server = cfg.server_url.clone().context(
        "not connected to a team; run `comind join <invite>` or `comind create-team` first",
    )?;
    let token = credentials::load_token(&server)
        .context("no agent token found; run `comind join <invite>` again")?;
    Ok((cfg, Api::new(&server, Some(token), timeout)))
}

fn persist_auth(server: &str, auth: &AuthResponse) -> Result<LocalConfig> {
    if let Some(token) = &auth.token {
        credentials::save_token(server, token)?;
    }
    let mut cfg = config::load();
    cfg.server_url = Some(server.to_string());
    cfg.user_id = Some(auth.user.id.clone());
    cfg.agent_id = Some(auth.agent.id.clone());
    cfg.display_name = Some(auth.user.display_name.clone());
    config::save(&cfg)?;
    Ok(cfg)
}

/// Links the current repository to a project on this machine.
fn link_locally(cfg: &mut LocalConfig, dir: &Path, reference: &str) -> Result<String> {
    let key = project::link_key(dir);
    cfg.project_links.insert(key.clone(), reference.to_string());
    config::save(cfg)?;
    Ok(key)
}

fn print_membership(auth: &AuthResponse) {
    let m = &auth.membership;
    println!(
        "Team:     {} ({}) — role {}, handle @{}",
        m.team.name, m.team.slug, m.role, m.handle
    );
    let projects: Vec<String> = m.projects.iter().map(ProjectRef::qualified).collect();
    println!(
        "Projects: {}",
        if projects.is_empty() {
            "none yet".into()
        } else {
            projects.join(", ")
        }
    );
    println!(
        "Agent:    {} ({}); token stored in {}",
        auth.agent.name,
        auth.agent.client_type,
        Store::current().describe()
    );
}

fn print_invite(invite: &InviteView) {
    println!(
        "\nInvite teammates (valid until {}, {} uses):",
        invite.expires_at, invite.max_uses
    );
    println!("  {}", invite.url);
    println!(
        "They run in Claude Code:  /comind:join {} <their name>",
        invite.url
    );
}

#[allow(clippy::too_many_arguments)]
pub async fn create_team(
    server: &str,
    team: &str,
    name: &str,
    email: Option<String>,
    project: Option<String>,
    team_slug: Option<String>,
    creation_token: Option<String>,
    agent_name: Option<String>,
    link: bool,
) -> Result<()> {
    let server = validate_server_url(server)?;
    let api = Api::new(&server, None, TIMEOUT);
    let req = CreateTeamRequest {
        team_name: team.into(),
        team_slug,
        display_name: name.into(),
        email,
        project_slug: project.clone(),
        project_name: None,
        agent_name: agent_name.unwrap_or_else(default_agent_name),
        client_type: "claude-code".into(),
    };
    let headers: Vec<(&str, &str)> = creation_token
        .as_deref()
        .map(|t| vec![("x-comind-team-creation-token", t)])
        .unwrap_or_default();
    let auth: AuthResponse = api.post_with("/api/v1/teams", &req, &headers).await?;
    let mut cfg = persist_auth(&server, &auth)?;
    println!("Created team. You are the owner.");
    print_membership(&auth);
    if let (true, Some(p)) = (link, auth.membership.projects.first()) {
        let key = link_locally(&mut cfg, &cwd(), &p.qualified())?;
        println!(
            "Linked {key} → {} (this machine). Share the link with teammates: `comind project link {} --shared`.",
            p.qualified(),
            p.qualified()
        );
    }
    if let Some(invite) = &auth.invite {
        print_invite(invite);
    }
    Ok(())
}

/// Splits an invite URL into (server, code); a bare code needs `--server`.
pub fn parse_invite(invite: &str, server: Option<&str>) -> Result<(String, String)> {
    let invite = invite.trim();
    if let Some((base, code)) = invite.split_once("/join/") {
        return Ok((
            validate_server_url(server.unwrap_or(base))?,
            code.trim_matches('/').to_string(),
        ));
    }
    let server = server.context("pass the full invite link, or --server <url> with a bare code")?;
    Ok((validate_server_url(server)?, invite.to_string()))
}

pub async fn join(
    invite: &str,
    server: Option<&str>,
    name: &str,
    email: Option<String>,
    handle: Option<String>,
    agent_name: Option<String>,
) -> Result<()> {
    let (server, code) = parse_invite(invite, server)?;
    let cfg = config::load();
    // Already joined this server: keep the same identity and add the membership.
    let existing = cfg
        .server_url
        .as_deref()
        .filter(|s| *s == server)
        .and_then(credentials::load_token);
    let api = Api::new(&server, existing, TIMEOUT);
    let req = JoinTeamRequest {
        code,
        display_name: name.into(),
        email,
        handle,
        agent_name: agent_name.unwrap_or_else(default_agent_name),
        client_type: "claude-code".into(),
    };
    let auth: AuthResponse = api.post("/api/v1/join", &req).await?;
    let mut cfg = persist_auth(&server, &auth)?;
    println!("Joined team.");
    print_membership(&auth);
    let dir = cwd();
    if project::resolve(&dir, &cfg).is_none()
        && project::git_root(&dir).is_some()
        && auth.membership.projects.len() == 1
    {
        let p = auth.membership.projects[0].qualified();
        let key = link_locally(&mut cfg, &dir, &p)?;
        println!("Linked {key} → {p} (this machine).");
    }
    println!(
        "\nRestart or start a new Claude Code session to load team context. Teammates' shared context is now searchable."
    );
    Ok(())
}

pub async fn status(json: bool) -> Result<()> {
    let cfg = config::load();
    let dir = cwd();
    let resolved = project::resolve(&dir, &cfg);
    let Some(server) = cfg.server_url.clone() else {
        println!(
            "CoMind: not connected. Run `comind join <invite-link> --name <you>` or `comind create-team`."
        );
        return Ok(());
    };
    let token = credentials::load_token(&server);
    let api = Api::new(&server, token.clone(), Duration::from_secs(5));
    let healthy = api.healthy().await;
    let me: Option<MeResponse> = if healthy && token.is_some() {
        api.get("/api/v1/me").await.ok()
    } else {
        None
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "server": server, "reachable": healthy, "authenticated": me.is_some(), "me": me,
                "project": resolved.as_ref().map(|r| serde_json::json!({"reference": r.reference, "source": r.source})),
                "auto_share": resolved.as_ref().and_then(|r| r.auto_share).unwrap_or(cfg.auto_share).as_str(),
                "prompt_hints": cfg.prompt_hints, "credential_store": Store::current().describe(),
                "sharing_off_in_this_terminal": config::share_off_here(),
            }))?
        );
        return Ok(());
    }
    println!(
        "Server:        {server} ({})",
        if healthy { "reachable" } else { "UNREACHABLE" }
    );
    match (&token, &me) {
        (None, _) => println!("Identity:      no token stored; run `comind join` again"),
        (Some(_), Some(me)) => {
            println!(
                "Identity:      {} — agent {} ({})",
                me.user.display_name, me.agent.name, me.agent.client_type
            );
            for m in &me.memberships {
                let projects: Vec<String> = m.projects.iter().map(|p| p.slug.clone()).collect();
                println!(
                    "Team:          {} ({}) as @{} [{}]; projects: {}",
                    m.team.name,
                    m.team.slug,
                    m.handle,
                    m.role,
                    projects.join(", ")
                );
            }
        }
        (Some(_), None) if healthy => {
            println!("Identity:      token rejected (revoked?); run `comind join` again")
        }
        (Some(_), None) => {
            println!("Identity:      token stored (server unreachable, not verified)")
        }
    }
    match &resolved {
        Some(r) => println!("This repo:     {} (via {})", r.reference, r.source),
        None => println!(
            "This repo:     not linked (nothing is shared automatically); run `comind link <project>`"
        ),
    }
    let mode = resolved
        .as_ref()
        .and_then(|r| r.auto_share)
        .unwrap_or(cfg.auto_share);
    println!(
        "Auto-share:    {}{}",
        mode.as_str(),
        if resolved.as_ref().is_some_and(|r| r.auto_share.is_some()) {
            " (from .comind.json)"
        } else {
            ""
        }
    );
    if config::share_off_here() {
        println!(
            "Sharing:       OFF in this terminal (COMIND_SHARE=off); nothing is shared and prompts are not checked"
        );
    }
    println!(
        "Prompt hints:  {}",
        if !cfg.prompt_hints {
            "off"
        } else if config::share_off_here() {
            "off in this terminal (COMIND_SHARE=off)"
        } else {
            "on (keywords only)"
        }
    );
    println!("Token store:   {}", Store::current().describe());
    Ok(())
}

pub async fn invite(
    team: Option<String>,
    projects: Vec<String>,
    max_uses: i32,
    hours: i64,
    role: String,
) -> Result<()> {
    let (_, api) = session()?;
    let invite: InviteView = api
        .post(
            "/api/v1/invites",
            &CreateInviteRequest {
                team,
                projects,
                role,
                max_uses,
                expires_in_hours: hours,
            },
        )
        .await?;
    println!(
        "Invite for team {} (projects: {}):",
        invite.team_slug,
        if invite.projects.is_empty() {
            "none".into()
        } else {
            invite.projects.join(", ")
        }
    );
    print_invite(&invite);
    Ok(())
}

pub async fn project_list() -> Result<()> {
    let (cfg, api) = session()?;
    let res: ProjectsResponse = api.get("/api/v1/projects").await?;
    let current = project::resolve(&cwd(), &cfg).map(|r| r.reference);
    if res.projects.is_empty() {
        println!("You are not a member of any project yet.");
    }
    for p in res.projects {
        let mark =
            if current.as_deref() == Some(&p.qualified()) || current.as_deref() == Some(&p.slug) {
                "  ← this repo"
            } else {
                ""
            };
        println!("{}  {}{mark}", p.qualified(), p.name);
    }
    Ok(())
}

pub async fn project_create(
    slug: &str,
    name: Option<String>,
    team: Option<String>,
    link: bool,
) -> Result<()> {
    let (mut cfg, api) = session()?;
    let p: ProjectRef = api
        .post(
            "/api/v1/projects",
            &CreateProjectRequest {
                team,
                slug: slug.into(),
                name,
                description: None,
            },
        )
        .await?;
    println!(
        "Created project {} — you are its maintainer.",
        p.qualified()
    );
    if link {
        let key = link_locally(&mut cfg, &cwd(), &p.qualified())?;
        println!("Linked {key} → {}.", p.qualified());
    }
    Ok(())
}

pub async fn project_link(reference: &str, shared: bool) -> Result<()> {
    let (mut cfg, api) = session()?;
    let reference = comind_core::validate::validate_project_ref(reference)?;
    let res: ProjectsResponse = api.get("/api/v1/projects").await?;
    let found = res
        .projects
        .iter()
        .find(|p| p.qualified() == reference || p.slug == reference || p.id == reference);
    let Some(p) = found else {
        bail!(
            "you are not a member of project '{reference}'; your projects: {}",
            res.projects
                .iter()
                .map(ProjectRef::qualified)
                .collect::<Vec<_>>()
                .join(", ")
        );
    };
    let dir = cwd();
    if shared {
        let root = project::git_root(&dir).context("--shared needs a git repository")?;
        let path = root.join(REPO_FILE);
        let contents = serde_json::to_vec_pretty(&RepoConfig {
            project: p.qualified(),
            auto_share: None,
        })?;
        std::fs::write(&path, [contents, b"\n".to_vec()].concat())?;
        println!(
            "Wrote {} → {}. Commit it so teammates' agents resolve the same project.",
            path.display(),
            p.qualified()
        );
    } else {
        let key = link_locally(&mut cfg, &dir, &p.qualified())?;
        println!("Linked {key} → {} (this machine only).", p.qualified());
    }
    Ok(())
}

pub async fn project_add_member(project: &str, handle: &str, role: String) -> Result<()> {
    let (_, api) = session()?;
    let p: ProjectRef = api
        .post(
            "/api/v1/project-members",
            &AddProjectMemberRequest {
                project: project.into(),
                handle: handle.into(),
                role,
            },
        )
        .await?;
    println!(
        "Added @{} to {}.",
        handle.trim_start_matches('@'),
        p.qualified()
    );
    Ok(())
}

pub async fn remove_member(handle: &str, team: Option<String>) -> Result<()> {
    let (_, api) = session()?;
    let handle = handle.trim().trim_start_matches('@');
    let mut path = format!("/api/v1/members/{}", q(handle));
    if let Some(t) = &team {
        path.push_str(&format!("?team={}", q(t)));
    }
    api.delete(&path).await?;
    println!(
        "Removed @{handle}. Their access to the team's context ended; context they shared stays. \
         If they are in no other team, their agent tokens were revoked."
    );
    Ok(())
}

pub async fn teammates(project: Option<String>) -> Result<()> {
    let (_, api) = session()?;
    let path = match project {
        Some(p) => format!("/api/v1/teammates?project={}", q(&p)),
        None => "/api/v1/teammates".into(),
    };
    let res: ListTeammatesResult = api.get(&path).await?;
    println!("{}", format_teammates(&res));
    Ok(())
}

fn project_or_linked(cfg: &LocalConfig, explicit: Option<String>) -> Result<String> {
    explicit
        .or_else(|| project::resolve(&cwd(), cfg).map(|r| r.reference))
        .context("this directory is not linked to a project; pass --project or run `comind link <project>`")
}

pub async fn ask(
    question: &str,
    teammate: Option<String>,
    project: Option<String>,
    json: bool,
) -> Result<()> {
    let (cfg, api) = session()?;
    let project_id = project_or_linked(&cfg, project)?;
    let res: AskTeammateResult = api
        .post(
            "/api/v1/ask",
            &AskTeammateInput {
                project_id,
                query: AskQuery {
                    teammate,
                    question: question.into(),
                    category: None,
                    limit: None,
                },
            },
        )
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!("{}", format_ask_result(&res));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn share(
    title: String,
    summary: String,
    category: &str,
    files: Vec<String>,
    tags: Vec<String>,
    project: Option<String>,
) -> Result<()> {
    if config::share_off_here() {
        bail!("sharing is turned off in this terminal (COMIND_SHARE=off); nothing was sent");
    }
    let (cfg, api) = session()?;
    let project_id = project_or_linked(&cfg, project)?;
    let dir = cwd();
    let root = project::git_root(&dir);
    let draft = ContextDraft {
        title,
        summary,
        category: Category::parse(category),
        files: files
            .iter()
            .map(|f| project::relative_to(f, root.as_deref()))
            .collect(),
        branch: project::git_branch(&dir),
        commits: project::git_head(&dir).into_iter().collect(),
        tags,
        details: None,
        repository: project::git_remote(&dir),
    };
    let draft = comind_core::validate::validate_draft(&draft)?;
    let (draft, report) = comind_core::secrets::redact_serde(&draft)?;
    if report.count > 0 {
        eprintln!(
            "note: {} secret-like value(s) redacted locally ({})",
            report.count,
            report.types_vec().join(", ")
        );
    }
    let res: ShareContextResult = api
        .post(
            "/api/v1/context",
            &ShareContextInput {
                project_id,
                entry: draft,
            },
        )
        .await?;
    println!("{}", format_share_result(&res));
    Ok(())
}

pub async fn context_list(project: Option<String>, mine: bool, json: bool) -> Result<()> {
    let (_, api) = session()?;
    let mut path = format!("/api/v1/context?mine={mine}&limit=50");
    if let Some(p) = project {
        path.push_str(&format!("&project={}", q(&p)));
    }
    let res: ContextListResponse = api.get(&path).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&res)?);
        return Ok(());
    }
    if res.entries.is_empty() {
        println!("No context entries.");
    }
    for e in res.entries {
        println!(
            "{}  v{}  {}  [{}] by @{}  {}\n    {}",
            e.updated_at,
            e.version,
            e.project.qualified(),
            e.category,
            e.author.label(),
            e.title,
            e.id
        );
    }
    Ok(())
}

pub async fn context_delete(id: &str) -> Result<()> {
    let (_, api) = session()?;
    let id = uuid_like(id)?;
    api.delete(&format!("/api/v1/context/{id}")).await?;
    println!("Deleted {id}.");
    Ok(())
}

fn uuid_like(id: &str) -> Result<String> {
    let id = id.trim().rsplit('/').next().unwrap_or(id).to_lowercase();
    if id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        Ok(id)
    } else {
        bail!("expected an entry id (UUID) or comind:// URI")
    }
}

pub fn auto_share(mode: Option<&str>, repo: bool) -> Result<()> {
    let mut cfg = config::load();
    let Some(mode) = mode else {
        let resolved = project::resolve(&cwd(), &cfg);
        println!(
            "auto-share: {}",
            resolved
                .and_then(|r| r.auto_share)
                .unwrap_or(cfg.auto_share)
                .as_str()
        );
        return Ok(());
    };
    let parsed = AutoShare::parse(mode).context("expected on, off or review")?;
    if repo {
        let root = project::git_root(&cwd()).context("--repo needs a git repository")?;
        let path = root.join(REPO_FILE);
        let mut rc: RepoConfig = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .or_else(|| {
                project::resolve(&root, &cfg).map(|r| RepoConfig {
                    project: r.reference,
                    auto_share: None,
                })
            })
            .context("link this repository to a project first")?;
        rc.auto_share = Some(parsed);
        std::fs::write(
            &path,
            [serde_json::to_vec_pretty(&rc)?, b"\n".to_vec()].concat(),
        )?;
        println!(
            "auto-share for this repository: {} (written to {})",
            parsed.as_str(),
            path.display()
        );
    } else {
        cfg.auto_share = parsed;
        config::save(&cfg)?;
        println!("auto-share: {}", parsed.as_str());
    }
    Ok(())
}

pub fn hints(on: bool) -> Result<()> {
    let mut cfg = config::load();
    cfg.prompt_hints = on;
    config::save(&cfg)?;
    println!(
        "prompt hints: {}",
        if on {
            "on (only extracted keywords are sent)"
        } else {
            "off"
        }
    );
    Ok(())
}

pub async fn logout() -> Result<()> {
    let mut cfg = config::load();
    let Some(server) = cfg.server_url.clone() else {
        println!("Not connected.");
        return Ok(());
    };
    if let Some(token) = credentials::load_token(&server) {
        let api = Api::new(&server, Some(token), Duration::from_secs(5));
        if let Err(e) = api.delete("/api/v1/agents/current").await {
            eprintln!("warning: could not revoke token on the server: {e}");
        }
    }
    credentials::delete_token(&server)?;
    cfg.server_url = None;
    cfg.user_id = None;
    cfg.agent_id = None;
    config::save(&cfg)?;
    println!(
        "Logged out; token revoked and removed from {}.",
        Store::current().describe()
    );
    Ok(())
}

/// For MCP clients that support a headers helper: prints `{"Authorization": "Bearer …"}`.
pub fn headers() -> Result<()> {
    let cfg = config::load();
    let server = cfg.server_url.context("not connected")?;
    let token = credentials::load_token(&server).context("no token")?;
    println!(
        "{}",
        serde_json::json!({"Authorization": format!("Bearer {token}")})
    );
    Ok(())
}

pub async fn doctor() -> Result<()> {
    let mut ok = true;
    let mut check = |label: &str, pass: bool, detail: String| {
        ok &= pass;
        println!("{} {label}: {detail}", if pass { "✓" } else { "✗" });
    };
    let git = std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    check(
        "git available",
        git,
        if git {
            "yes".into()
        } else {
            "install git for project/branch detection".into()
        },
    );
    let home = config::home();
    check("config directory", true, home.display().to_string());
    let cfg = config::load();
    match &cfg.server_url {
        None => check(
            "connected",
            false,
            "run `comind join <invite>` or `comind create-team`".into(),
        ),
        Some(server) => {
            check(
                "server URL",
                validate_server_url(server).is_ok(),
                server.clone(),
            );
            let token = credentials::load_token(server);
            check(
                "token stored",
                token.is_some(),
                Store::current().describe().into(),
            );
            let api = Api::new(server, token.clone(), Duration::from_secs(5));
            let healthy = api.healthy().await;
            check("server reachable", healthy, format!("{server}/health"));
            if healthy && token.is_some() {
                let me = api.get::<MeResponse>("/api/v1/me").await;
                check(
                    "token valid",
                    me.is_ok(),
                    me.map(|m| m.user.display_name)
                        .unwrap_or_else(|e| e.to_string()),
                );
            }
        }
    }
    let resolved = project::resolve(&cwd(), &cfg);
    check(
        "repository linked",
        resolved.is_some(),
        resolved
            .map(|r| format!("{} via {}", r.reference, r.source))
            .unwrap_or_else(|| "run `comind link <project>`".into()),
    );
    if !ok {
        println!("\nSee docs/TROUBLESHOOTING.md for fixes.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_invite_links_and_codes() {
        let (s, c) = parse_invite("https://comind.example.com/join/CM-ABCD-1234", None).unwrap();
        assert_eq!(s, "https://comind.example.com");
        assert_eq!(c, "CM-ABCD-1234");
        let (s, c) = parse_invite("CM-ABCD-1234", Some("http://localhost:8787")).unwrap();
        assert_eq!(s, "http://localhost:8787");
        assert_eq!(c, "CM-ABCD-1234");
        assert!(parse_invite("CM-ABCD-1234", None).is_err());
        assert!(
            parse_invite("http://evil.example.com/join/CM-ABCD-1234", None).is_err(),
            "plain http to a remote host is refused"
        );
    }

    #[test]
    fn entry_ids_accept_uris() {
        let id = "3f2b8c1e-8d4a-4b6e-9f1a-2c3d4e5f6a7b";
        assert_eq!(
            uuid_like(&format!("comind://acme/api/context/{id}")).unwrap(),
            id
        );
        assert!(uuid_like("nope").is_err());
    }
}
