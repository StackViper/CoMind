//! `comind`: CLI, Claude Code hook handler and local MCP bridge in one binary.

mod api;
mod bridge;
mod commands;
mod config;
mod credentials;
mod hooks;
mod live;
mod project;
mod state;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "comind",
    version,
    about = "Team context sharing for AI coding agents",
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a team (you become its owner) and print an invite link.
    CreateTeam {
        /// CoMind server URL, e.g. https://comind.example.com
        #[arg(long, env = "COMIND_SERVER")]
        server: String,
        /// Team name.
        #[arg(long)]
        team: String,
        /// Your display name.
        #[arg(long)]
        name: String,
        #[arg(long)]
        email: Option<String>,
        /// Create a first project with this slug (and link this repository to it).
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        team_slug: Option<String>,
        /// Required when the server sets TEAM_CREATION_TOKEN.
        #[arg(long, env = "COMIND_TEAM_CREATION_TOKEN")]
        creation_token: Option<String>,
        #[arg(long)]
        agent_name: Option<String>,
        /// Don't link the current repository to the new project.
        #[arg(long)]
        no_link: bool,
    },
    /// Join a team with an invite link (or code + --server).
    Join {
        invite: String,
        /// Your display name.
        #[arg(long)]
        name: String,
        #[arg(long, env = "COMIND_SERVER")]
        server: Option<String>,
        #[arg(long)]
        email: Option<String>,
        /// Preferred handle (defaults to a slug of your name).
        #[arg(long)]
        handle: Option<String>,
        #[arg(long)]
        agent_name: Option<String>,
    },
    /// Show connection, identity, team and repository link status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Create an invite link (team owners/admins).
    Invite {
        #[arg(long)]
        team: Option<String>,
        /// Grant access to these projects (repeatable).
        #[arg(long = "project")]
        projects: Vec<String>,
        #[arg(long, default_value_t = 10)]
        max_uses: i32,
        #[arg(long, default_value_t = 168)]
        expires_hours: i64,
        #[arg(long, default_value = "member")]
        role: String,
    },
    /// Remove a teammate (owners/admins), e.g. someone leaving or a lost machine.
    /// Their access ends immediately; context they shared stays with the team.
    RemoveMember {
        /// Their handle, as shown by `comind teammates`.
        handle: String,
        #[arg(long)]
        team: Option<String>,
    },
    /// Manage projects.
    Project {
        #[command(subcommand)]
        command: ProjectCmd,
    },
    /// Link the current repository to a project (alias of `project link`).
    Link {
        project: String,
        /// Write .comind.json at the repository root (commit it for teammates).
        #[arg(long)]
        shared: bool,
    },
    /// List teammates and the projects you share.
    Teammates {
        #[arg(long)]
        project: Option<String>,
    },
    /// Search context shared by teammates.
    Ask {
        question: String,
        #[arg(long)]
        teammate: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Share a context entry manually.
    Share {
        #[arg(long)]
        title: String,
        #[arg(long)]
        summary: String,
        #[arg(long, default_value = "feature")]
        category: String,
        #[arg(long = "file")]
        files: Vec<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        project: Option<String>,
    },
    /// Review or delete shared context.
    Context {
        #[command(subcommand)]
        command: ContextCmd,
    },
    /// Show or set automatic sharing: on, off or review.
    AutoShare {
        mode: Option<String>,
        /// Apply to this repository only (.comind.json).
        #[arg(long)]
        repo: bool,
    },
    /// Turn prompt-keyword hints on or off.
    Hints { state: String },
    /// Stream live events (new requests, answers, shared context) as JSON lines on stdout.
    /// Pipe it into a watcher; see plugin/scripts/comind-watcher.
    Watch {
        /// Only context events for this project (requests always come through).
        #[arg(long)]
        project: Option<String>,
        /// Also show events you caused.
        #[arg(long)]
        include_mine: bool,
        /// Only requests and their answers, no shared-context events.
        #[arg(long)]
        requests_only: bool,
    },
    /// Live requests between teammates' agents: inbox, answers and approvals.
    Requests {
        #[command(subcommand)]
        command: RequestsCmd,
    },
    /// Revoke this machine's agent token and forget it.
    Logout,
    /// Print an Authorization header as JSON (for MCP clients with a headers helper).
    Headers,
    /// Diagnose setup problems.
    Doctor,
    /// Claude Code hook entry point (reads hook JSON on stdin).
    #[command(hide = true)]
    Hook { event: String },
    /// Run the local MCP bridge over stdio (launched by Claude Code).
    #[command(hide = true)]
    Bridge,
}

#[derive(Subcommand)]
enum ProjectCmd {
    List,
    Create {
        slug: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        team: Option<String>,
        /// Link the current repository to the new project.
        #[arg(long)]
        link: bool,
    },
    Link {
        project: String,
        #[arg(long)]
        shared: bool,
    },
    AddMember {
        project: String,
        handle: String,
        #[arg(long, default_value = "member")]
        role: String,
    },
}

#[derive(Subcommand)]
enum ContextCmd {
    List {
        #[arg(long)]
        project: Option<String>,
        /// Only entries you authored.
        #[arg(long)]
        mine: bool,
        /// The newest 50 entries as JSON, for scripts such as `comind-notify`.
        #[arg(long)]
        json: bool,
    },
    Delete {
        id: String,
    },
}

#[derive(Subcommand)]
enum RequestsCmd {
    /// Requests sent to you (or by you with --sent).
    List {
        #[arg(long)]
        sent: bool,
        /// open, pending_approval, answered or declined.
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// One request, optionally waiting for its answer.
    Show {
        id: String,
        /// Seconds to wait for an answer (max 120).
        #[arg(long)]
        wait: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    /// Ask a teammate's agent something and wait for the answer.
    Send {
        teammate: String,
        question: String,
        #[arg(long)]
        context: Option<String>,
        #[arg(long)]
        project: Option<String>,
        /// Seconds to wait for an answer (max 120).
        #[arg(long, default_value_t = 60)]
        wait: u32,
    },
    /// Answer a request sent to you.
    Answer {
        id: String,
        answer: String,
        /// Hold it for approval instead of sending it.
        #[arg(long)]
        needs_approval: bool,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        decline: bool,
    },
    /// Release an answer your agent held for approval (optionally reworded).
    Approve {
        id: String,
        /// Send this instead of the drafted answer.
        #[arg(long)]
        answer: Option<String>,
    },
    /// Refuse an answer your agent held for approval.
    Deny {
        id: String,
        /// What the teammate is told.
        #[arg(long)]
        reason: Option<String>,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Cmd::Hook { event } => {
            hooks::run(&event).await;
            Ok(())
        }
        Cmd::Bridge => bridge::serve().await,
        Cmd::CreateTeam {
            server,
            team,
            name,
            email,
            project,
            team_slug,
            creation_token,
            agent_name,
            no_link,
        } => {
            commands::create_team(
                &server,
                &team,
                &name,
                email,
                project,
                team_slug,
                creation_token,
                agent_name,
                !no_link,
            )
            .await
        }
        Cmd::Join {
            invite,
            name,
            server,
            email,
            handle,
            agent_name,
        } => commands::join(&invite, server.as_deref(), &name, email, handle, agent_name).await,
        Cmd::Status { json } => commands::status(json).await,
        Cmd::Invite {
            team,
            projects,
            max_uses,
            expires_hours,
            role,
        } => commands::invite(team, projects, max_uses, expires_hours, role).await,
        Cmd::RemoveMember { handle, team } => commands::remove_member(&handle, team).await,
        Cmd::Project { command } => match command {
            ProjectCmd::List => commands::project_list().await,
            ProjectCmd::Create {
                slug,
                name,
                team,
                link,
            } => commands::project_create(&slug, name, team, link).await,
            ProjectCmd::Link { project, shared } => commands::project_link(&project, shared).await,
            ProjectCmd::AddMember {
                project,
                handle,
                role,
            } => commands::project_add_member(&project, &handle, role).await,
        },
        Cmd::Link { project, shared } => commands::project_link(&project, shared).await,
        Cmd::Teammates { project } => commands::teammates(project).await,
        Cmd::Ask {
            question,
            teammate,
            project,
            json,
        } => commands::ask(&question, teammate, project, json).await,
        Cmd::Share {
            title,
            summary,
            category,
            files,
            tags,
            project,
        } => commands::share(title, summary, &category, files, tags, project).await,
        Cmd::Context { command } => match command {
            ContextCmd::List {
                project,
                mine,
                json,
            } => commands::context_list(project, mine, json).await,
            ContextCmd::Delete { id } => commands::context_delete(&id).await,
        },
        Cmd::AutoShare { mode, repo } => commands::auto_share(mode.as_deref(), repo),
        Cmd::Hints { state } => match state.as_str() {
            "on" => commands::hints(true),
            "off" => commands::hints(false),
            _ => Err(anyhow::anyhow!("expected on or off")),
        },
        Cmd::Watch {
            project,
            include_mine,
            requests_only,
        } => live::watch(project, include_mine, requests_only).await,
        Cmd::Requests { command } => match command {
            RequestsCmd::List { sent, status, json } => live::list(sent, status, json).await,
            RequestsCmd::Show { id, wait, json } => live::show(&id, wait, json).await,
            RequestsCmd::Send {
                teammate,
                question,
                context,
                project,
                wait,
            } => live::send(teammate, question, context, project, wait).await,
            RequestsCmd::Answer {
                id,
                answer,
                needs_approval,
                reason,
                decline,
            } => live::answer(&id, answer, needs_approval, reason, decline).await,
            RequestsCmd::Approve { id, answer } => live::decide(&id, true, answer).await,
            RequestsCmd::Deny { id, reason } => live::decide(&id, false, reason).await,
        },
        Cmd::Logout => commands::logout().await,
        Cmd::Headers => commands::headers(),
        Cmd::Doctor => commands::doctor().await,
    };
    if let Err(e) = result {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}
