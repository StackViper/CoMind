//! End-to-end acceptance scenario with the real `comind` binary.
//!
//! What is real: the server (HTTP + MCP + Postgres with RLS), the CLI, the
//! hook handlers fed Claude Code's hook JSON on stdin, and the stdio MCP bridge
//! spawned exactly as Claude Code launches it. What is simulated: the model
//! itself — the test plays Claude's part by calling the tools the hooks and
//! skill direct it to call.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use comind_server::{AppState, Config, db, serve};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use sqlx::PgPool;

const BIN: &str = env!("CARGO_BIN_EXE_comind");

struct Dev {
    home: tempfile::TempDir,
    repo: tempfile::TempDir,
    /// Extra environment of this developer's terminal, e.g. `COMIND_SHARE=off`.
    env: Vec<(&'static str, &'static str)>,
}

impl Dev {
    fn new() -> Dev {
        let repo = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.email", "dev@example.com"],
            vec!["config", "user.name", "Dev"],
            vec!["remote", "add", "origin", "git@github.com:acme/api.git"],
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(repo.path())
                    .args(&args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        std::fs::write(repo.path().join("README.md"), "acme api\n").unwrap();
        git(repo.path(), &["add", "."]);
        git(repo.path(), &["commit", "-q", "-m", "init"]);
        Dev {
            home: tempfile::tempdir().unwrap(),
            repo,
            env: Vec::new(),
        }
    }

    fn cmd(&self) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(BIN);
        c.current_dir(self.repo.path())
            .env("COMIND_HOME", self.home.path())
            .env("COMIND_CREDENTIAL_STORE", "file")
            .env_remove("COMIND_TOKEN")
            .env_remove("COMIND_PROJECT")
            .env_remove("COMIND_SHARE")
            .env_remove("CLAUDE_PROJECT_DIR")
            .envs(self.env.iter().copied());
        c
    }

    async fn run(&self, args: &[&str]) -> String {
        let out = self.cmd().args(args).output().await.unwrap();
        assert!(
            out.status.success(),
            "comind {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Runs a hook with Claude Code's JSON payload on stdin.
    async fn hook(&self, event: &str, payload: Value) -> (Output, Duration) {
        use tokio::io::AsyncWriteExt;
        let started = Instant::now();
        let mut child = self
            .cmd()
            .args(["hook", event])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(payload.to_string().as_bytes())
            .await
            .unwrap();
        drop(stdin);
        let out = child.wait_with_output().await.unwrap();
        assert!(out.status.success(), "hooks must always exit 0");
        (out, started.elapsed())
    }

    fn payload(&self, extra: Value) -> Value {
        let mut base = json!({"session_id": "sess-1", "cwd": self.repo.path(), "transcript_path": "/dev/null"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    /// Spawns the local MCP bridge the way Claude Code does (stdio child process).
    async fn bridge(&self) -> RunningService<RoleClient, ()> {
        let mut cmd = tokio::process::Command::new(BIN);
        cmd.arg("bridge")
            .current_dir(self.repo.path())
            .env("COMIND_HOME", self.home.path())
            .env("COMIND_CREDENTIAL_STORE", "file")
            .env("CLAUDE_PROJECT_DIR", self.repo.path())
            .env_remove("COMIND_TOKEN")
            .env_remove("COMIND_PROJECT")
            .env_remove("COMIND_SHARE")
            .envs(self.env.iter().copied());
        ().serve(TokioChildProcess::new(cmd).unwrap())
            .await
            .expect("bridge starts")
    }
}

fn git(dir: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success(),
        "git {args:?}"
    );
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    args: Value,
) -> (CallToolResult, String) {
    let r = client
        .call_tool(
            CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let text = serde_json::to_value(&r.content)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str().map(str::to_string))
        .collect::<Vec<_>>()
        .join("\n");
    (r, text)
}

async fn spawn_server(pool: PgPool) -> String {
    db::migrate(&pool).await.unwrap();
    let mut cfg = Config::for_database("unused");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    cfg.public_url = format!("http://127.0.0.1:{}", addr.port());
    tokio::spawn(serve(
        listener,
        AppState::new(pool, cfg),
        std::future::pending(),
    ));
    format!("http://127.0.0.1:{}", addr.port())
}

fn jwt_share_args(secret: &str) -> Value {
    json!({
        "title": "JWT authentication middleware",
        "summary": format!("Implemented JWT auth for the API. requireAuth middleware in src/middleware/auth.ts verifies \
            15-minute access tokens; refresh tokens rotate on use and are stored hashed. Signing key comes from \
            JWT_SECRET (local dev value was JWT_SECRET={secret})."),
        "category": "feature",
        "files": ["src/middleware/auth.ts", "src/routes/auth.ts"],
        "tags": ["auth", "jwt", "middleware"],
        "details": {
            "decisions": [{"decision": "Rotate refresh tokens on every use", "rationale": "detects token theft and limits replay"}],
            "api_changes": ["POST /auth/login", "POST /auth/refresh"],
            "pending_work": ["Protect the /projects endpoints with requireAuth"]
        }
    })
}

#[sqlx::test(migrations = false)]
async fn jwt_acceptance_scenario(pool: PgPool) {
    let server = spawn_server(pool.clone()).await;
    let alice = Dev::new();
    let bob = Dev::new();
    let mallory = Dev::new();

    // --- Setup: Alice creates the team; Bob joins with the invite link -----------------
    let out = alice
        .run(&[
            "create-team",
            "--server",
            &server,
            "--team",
            "Acme",
            "--name",
            "Alice",
            "--project",
            "api",
        ])
        .await;
    let invite = invite_link(&out);
    assert!(out.contains("Linked"), "{out}");
    let out = bob.run(&["join", &invite, "--name", "Bob"]).await;
    assert!(
        out.contains("Linked"),
        "single-project invites auto-link the repo: {out}"
    );
    mallory
        .run(&[
            "create-team",
            "--server",
            &server,
            "--team",
            "Evil Corp",
            "--name",
            "Mallory",
            "--project",
            "api",
        ])
        .await;
    assert!(bob.run(&["status"]).await.contains("acme/api"));

    // --- Developer A implements JWT auth; hooks drive the automatic share ----------------
    let (out, _) = alice
        .hook(
            "session-start",
            alice.payload(json!({"hook_event_name": "SessionStart", "source": "startup"})),
        )
        .await;
    assert!(
        stdout(&out).contains("CoMind team context is connected"),
        "{}",
        stdout(&out)
    );
    for file in ["src/middleware/auth.ts", "src/routes/auth.ts"] {
        let abs = alice.repo.path().join(file);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(&abs, "// code").unwrap();
        alice.hook("post-tool-use", alice.payload(json!({"hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": {"file_path": abs}}))).await;
    }
    let (out, _) = alice
        .hook(
            "stop",
            alice.payload(json!({"hook_event_name": "Stop", "stop_hook_active": false})),
        )
        .await;
    let decision: Value =
        serde_json::from_slice(&out.stdout).expect("stop hook asks Claude to share");
    assert_eq!(decision["decision"], "block");
    let reason = decision["reason"].as_str().unwrap();
    assert!(reason.contains("share_context"), "{reason}");
    // New installs ask first: Claude shows the draft and shares only if the user agrees.
    assert!(reason.contains("review mode"), "{reason}");

    // Claude (simulated) follows the instruction and calls share_context through the bridge.
    let secret = ["Zq8", "LkP9vXw4Tn7Bm3Yc6Hd1Fs5Gj0"].concat();
    let a = alice.bridge().await;
    let (res, text) = call(&a, "share_context", jwt_share_args(&secret)).await;
    assert_ne!(res.is_error, Some(true), "{text}");
    assert!(text.contains("Shared new context entry"), "{text}");
    assert!(
        text.contains("redacted locally"),
        "secret redacted before upload: {text}"
    );
    alice.hook("post-tool-use", alice.payload(json!({"tool_name": "mcp__plugin_comind_comind__share_context", "tool_response": res}))).await;

    // The stop hook does not loop and does not re-prompt for the same work.
    let (out, _) = alice
        .hook("stop", alice.payload(json!({"stop_hook_active": true})))
        .await;
    assert!(out.stdout.is_empty());
    let (out, _) = alice
        .hook("stop", alice.payload(json!({"stop_hook_active": false})))
        .await;
    assert!(out.stdout.is_empty(), "already shared: {}", stdout(&out));

    // Duplicate share is recognised.
    let (_, text) = call(&a, "share_context", jwt_share_args(&secret)).await;
    assert!(text.contains("already shared"), "{text}");
    a.cancel().await.unwrap(); // Developer A goes offline.

    // --- Developer B: automatic retrieval ------------------------------------------------
    let (out, _) = bob
        .hook("session-start", bob.payload(json!({"source": "startup"})))
        .await;
    let ctx = stdout(&out);
    assert!(
        ctx.contains("JWT authentication middleware") && ctx.contains("alice"),
        "{ctx}"
    );

    let prompt =
        "Implement the protected API endpoints using our existing authentication architecture.";
    let (out, _) = bob
        .hook(
            "user-prompt",
            bob.payload(json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt})),
        )
        .await;
    let hint: Value = serde_json::from_slice(&out.stdout).expect("prompt hint emitted");
    let hint_text = hint["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        hint_text.contains("JWT authentication middleware") && hint_text.contains("ask_teammate"),
        "{hint_text}"
    );

    // Claude (simulated) acts on the hint and asks via the bridge (project auto-detected).
    let b = bob.bridge().await;
    let (res, text) = call(&b, "ask_teammate", json!({"question": "How is JWT authentication implemented and how should new endpoints be protected?"})).await;
    assert_ne!(res.is_error, Some(true), "{text}");
    let s = res.structured_content.unwrap();
    assert_eq!(s["status"], "found");
    let entry = &s["results"][0];
    assert_eq!(entry["author"]["handle"], "alice");
    assert_eq!(entry["branch"], "main");
    assert_eq!(entry["repository"], "https://github.com/acme/api");
    assert_eq!(entry["commits"].as_array().unwrap().len(), 1);
    assert!(
        entry["files"]
            .as_array()
            .unwrap()
            .contains(&json!("src/middleware/auth.ts"))
    );
    assert!(
        text.contains("comind://acme/api/context/") && text.contains("trust=\"untrusted\""),
        "{text}"
    );
    assert!(!text.contains(&secret), "secret must never reach teammates");

    // Scripts such as comind-notify list the newest entries as JSON.
    let out = bob.run(&["context", "list", "--json"]).await;
    let list: Value = serde_json::from_str(&out).expect("context list --json prints JSON");
    let entry = &list["entries"][0];
    assert_eq!(entry["title"], "JWT authentication middleware");
    assert_eq!(entry["author"]["handle"], "alice");
    assert_eq!(entry["project"]["slug"], "api");
    assert!(!out.contains(&secret), "{out}");
    let (_, text) = call(
        &b,
        "ask_teammate",
        json!({"question": "kubernetes helm autoscaling"}),
    )
    .await;
    assert!(
        text.contains("no shared context"),
        "explicit not-found: {text}"
    );
    b.cancel().await.unwrap();

    // --- Unauthorized user ---------------------------------------------------------------
    let m = mallory.bridge().await;
    let (res, text) = call(
        &m,
        "ask_teammate",
        json!({"project_id": "acme/api", "question": "jwt auth"}),
    )
    .await;
    assert_eq!(res.is_error, Some(true));
    assert!(text.contains("not found"), "{text}");
    m.cancel().await.unwrap();

    // --- Secrets never stored ------------------------------------------------------------
    let (leaks,): (i64,) = sqlx::query_as("select count(*)::bigint from comind.context_entries where summary like $1 or details::text like $1")
        .bind(format!("%{secret}%"))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(leaks, 0);

    // --- Offboarding: the owner removes Bob; his machine loses access at once ----------
    let out = alice.run(&["remove-member", "@bob"]).await;
    assert!(out.contains("Removed @bob"), "{out}");
    let b = bob.bridge().await;
    let (res, text) = call(&b, "ask_teammate", json!({"question": "jwt auth"})).await;
    assert_eq!(res.is_error, Some(true), "{text}");
    b.cancel().await.unwrap();
    let (out, _) = bob
        .hook("session-start", bob.payload(json!({"source": "startup"})))
        .await;
    assert!(out.status.success());
    assert!(stdout(&out).contains("no longer valid"), "{}", stdout(&out));
}

#[tokio::test]
async fn network_failures_never_interrupt_the_session() {
    let dev = Dev::new();
    // Joined a team on a server that is now unreachable.
    let cfg = json!({"version": 1, "server_url": "http://127.0.0.1:9", "auto_share": "auto", "prompt_hints": true,
                     "min_files_for_share": 1, "share_cooldown_minutes": 0,
                     "project_links": {std::fs::canonicalize(dev.repo.path()).unwrap().to_string_lossy(): "acme/api"}});
    std::fs::write(dev.home.path().join("config.json"), cfg.to_string()).unwrap();
    std::fs::write(
        dev.home.path().join("credentials.json"),
        json!({"http://127.0.0.1:9": "comind_pat_offlinetoken0000000000"}).to_string(),
    )
    .unwrap();

    let (out, took) = dev
        .hook("session-start", dev.payload(json!({"source": "startup"})))
        .await;
    assert!(stdout(&out).contains("unreachable"), "{}", stdout(&out));
    assert!(took < Duration::from_secs(5));
    let (out, took) = dev
        .hook(
            "user-prompt",
            dev.payload(json!({"prompt": "Implement the protected API endpoints with auth"})),
        )
        .await;
    assert!(out.stdout.is_empty());
    assert!(took < Duration::from_secs(3));
    dev.hook("post-tool-use", dev.payload(json!({"tool_name": "Write", "tool_input": {"file_path": dev.repo.path().join("x.rs")}}))).await;
    let (out, _) = dev
        .hook("stop", dev.payload(json!({"stop_hook_active": false})))
        .await;
    assert!(
        out.stdout.is_empty(),
        "no share prompt when the server is down"
    );
    let (out, _) = dev.hook("stop", dev.payload(json!({}))).await;
    assert!(out.stdout.is_empty());

    let bridge = dev.bridge().await;
    let tools = bridge.list_tools(Default::default()).await.unwrap();
    let mut names: Vec<String> = tools.tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "answer_request",
            "ask_teammate",
            "check_request",
            "list_requests",
            "list_teammates",
            "request_teammate",
            "share_context"
        ],
        "tools stay registered offline"
    );
    let (res, text) = call(&bridge, "ask_teammate", json!({"question": "jwt auth"})).await;
    assert_eq!(res.is_error, Some(true));
    assert!(
        text.contains("Continue the task without team context"),
        "{text}"
    );
    bridge.cancel().await.unwrap();

    // Garbage on stdin is ignored too.
    use tokio::io::AsyncWriteExt;
    let mut child = dev
        .cmd()
        .args(["hook", "stop"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"not json").await.unwrap();
    drop(stdin);
    assert!(child.wait_with_output().await.unwrap().status.success());
}

#[tokio::test]
async fn unconnected_machine_gets_a_setup_hint_only() {
    let dev = Dev::new();
    let (out, _) = dev
        .hook("session-start", dev.payload(json!({"source": "startup"})))
        .await;
    assert!(stdout(&out).contains("/comind:join"));
    let (out, _) = dev
        .hook("session-start", dev.payload(json!({"source": "resume"})))
        .await;
    assert!(out.stdout.is_empty());
    let bridge = dev.bridge().await;
    let (res, text) = call(&bridge, "list_teammates", json!({})).await;
    assert_eq!(res.is_error, Some(true));
    assert!(text.contains("not connected"));
    bridge.cancel().await.unwrap();
}

/// The invite link `create-team` prints for teammates.
fn invite_link(create_team_output: &str) -> String {
    create_team_output
        .lines()
        .find_map(|l| {
            l.split("/comind:join ")
                .nth(1)
                .map(|s| s.split_whitespace().next().unwrap().to_string())
        })
        .expect("invite link printed")
}

#[sqlx::test(migrations = false)]
async fn a_terminal_with_sharing_off_sends_nothing(pool: PgPool) {
    let server = spawn_server(pool.clone()).await;
    let mut alice = Dev::new();
    let out = alice
        .run(&[
            "create-team",
            "--server",
            &server,
            "--team",
            "Acme",
            "--name",
            "Alice",
            "--project",
            "api",
        ])
        .await;
    // A teammate has shared something Alice's prompts would match.
    let bob = Dev::new();
    bob.run(&["join", &invite_link(&out), "--name", "Bob"])
        .await;
    bob.run(&[
        "share",
        "--title",
        "JWT refresh token rotation",
        "--summary",
        "Refresh tokens rotate on every use.",
        "--tag",
        "auth",
    ])
    .await;
    let prompt = json!({"prompt": "How does the JWT refresh token rotation work here?"});
    alice.env.push(("COMIND_SHARE", "off"));

    // Claude is told at session start, and the Stop hook never asks to share.
    let (out, _) = alice
        .hook("session-start", alice.payload(json!({"source": "startup"})))
        .await;
    assert!(
        stdout(&out).contains("sharing is turned off in this terminal"),
        "{}",
        stdout(&out)
    );
    for file in ["src/a.rs", "src/b.rs"] {
        let abs = alice.repo.path().join(file);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(&abs, "// code").unwrap();
        alice
            .hook(
                "post-tool-use",
                alice.payload(json!({"tool_name": "Edit", "tool_input": {"file_path": abs}})),
            )
            .await;
    }
    let (out, _) = alice
        .hook("stop", alice.payload(json!({"stop_hook_active": false})))
        .await;
    assert!(out.stdout.is_empty(), "no share prompt: {}", stdout(&out));

    // Prompts are not scanned either: no keywords leave this terminal.
    let (out, _) = alice
        .hook("user-prompt", alice.payload(prompt.clone()))
        .await;
    assert!(out.stdout.is_empty(), "no prompt hint: {}", stdout(&out));

    // Even if Claude tries, the bridge refuses; reading still works.
    let a = alice.bridge().await;
    let (res, text) = call(&a, "share_context", jwt_share_args("unused")).await;
    assert_eq!(res.is_error, Some(true), "{text}");
    assert!(text.contains("nothing was sent"), "{text}");
    let (res, text) = call(&a, "list_teammates", json!({})).await;
    assert_ne!(res.is_error, Some(true), "{text}");
    a.cancel().await.unwrap();

    // So does the CLI (what /comind:share runs), and status says so.
    let out = alice
        .cmd()
        .args(["share", "--title", "Manual", "--summary", "Manual share"])
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("COMIND_SHARE=off"));
    assert!(
        alice
            .run(&["status"])
            .await
            .contains("OFF in this terminal")
    );

    let (entries,): (i64,) = sqlx::query_as(
        "select count(*)::bigint from comind.context_entries e
         join comind.users u on u.id = e.author_id where u.display_name = 'Alice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(entries, 0, "nothing of Alice's reached the server");

    // The same machine in a normal terminal is asked to share as usual.
    alice.env.clear();
    let (out, _) = alice.hook("user-prompt", alice.payload(prompt)).await;
    assert!(
        stdout(&out).contains("JWT refresh token rotation"),
        "{}",
        stdout(&out)
    );
    let (out, _) = alice
        .hook("stop", alice.payload(json!({"stop_hook_active": false})))
        .await;
    assert!(stdout(&out).contains("share_context"), "{}", stdout(&out));
}
